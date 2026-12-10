import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { deploymentTarget, imageSpecs, manifestDigests } from './release.mjs';

const oid = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;
const execute = (file, args) => execFileSync(file, args, { encoding: 'utf8' }).trim();

function configuredDestination(env) {
  const { GITHUB_EVENT_NAME: event, GITHUB_REF: ref, CD_PROJECT: project, CD_APP: app,
    PRODUCTION_ORG: prod = '', STAGING_ORG: stage = '', MANUAL_ORG: manualOrg = '' } = env;
  if (event === 'workflow_dispatch') {
    deploymentTarget({ repository: env.GITHUB_REPOSITORY, project: env.MANUAL_PROJECT, app: env.MANUAL_APP, org: manualOrg });
  }
  const sameApp = project && app && project === env.MANUAL_PROJECT && app === env.MANUAL_APP;
  const managed = event === 'push' ? Boolean(project || app || prod || stage) :
    event === 'workflow_dispatch' && sameApp && (prod || stage) &&
      (!manualOrg || [prod, stage].some(org => org.toLowerCase() === manualOrg.toLowerCase()));
  if (!managed) return event === 'workflow_dispatch' ? 'manual' : 'checks';
  if (!project || !app || !prod || !stage || prod.toLowerCase() === stage.toLowerCase()) {
    throw new Error('Configure CD_PROJECT, CD_APP and distinct CD_ORG and STAGING_CD_ORG organizations');
  }
  for (const [branch, org, environment] of [['dev', stage, 'staging'], ['main', prod, 'production']]) {
    if (ref === 'refs/heads/' + branch && (event === 'push' || manualOrg.toLowerCase() === org.toLowerCase())) {
      return environment;
    }
  }
  throw new Error('Choose the configured staging organization on dev or production organization on main');
}

export function releaseDestination(env) {
  const destination = configuredDestination(env);
  if (env.HOTFIX !== 'true') return destination;
  if (env.GITHUB_EVENT_NAME !== 'workflow_dispatch' || destination !== 'production') {
    throw new Error('Select hotfix only on main with the configured production target');
  }
  return 'hotfix';
}

export function requireHotfixIncluded(candidate, dev, invoke = execute) {
  if (!oid.test(candidate) || !oid.test(dev)) throw new Error('Invalid hotfix or dev revision');
  // Start before the main PR so a later revert on dev still counts as a missing change.
  const base = invoke('git', ['merge-base', candidate + '^1', dev]);
  const devTree = invoke('git', ['rev-parse', dev + '^{tree}']);
  const merge = ['merge-tree', '--write-tree', '--merge-base=' + base, dev, candidate];
  try {
    if (invoke('git', merge) === devTree) return;
  } catch (error) {
    if (error.status !== 1) throw error;
    throw new Error('Resolve the main hotfix conflict on dev before deploying ' + candidate, { cause: error });
  }
  throw new Error('Sync the main hotfix into dev before deploying ' + candidate);
}

export function releaseInputsMatch(source, candidate, candidateTree, invoke = execute) {
  if (!oid.test(source) || !oid.test(candidate) || !oid.test(candidateTree)) throw new Error('Invalid Git revision');
  // A force-updated dev branch can leave successful runs whose commits are no longer in the clone.
  try {
    if (invoke('git', ['rev-parse', '--quiet', '--verify', source + '^{tree}']) === candidateTree) return true;
    invoke('git', ['merge-base', '--is-ancestor', source, candidate]);
  } catch (error) {
    if (error.status === 1) return false;
    throw error;
  }
  const delta = JSON.parse(invoke('bash', ['.chrono-harness/ci/app-jobs.sh', source, candidate]));
  const flags = [delta.web, delta.api, delta.spec];
  if (!flags.every(value => typeof value === 'boolean')) throw new Error('Invalid release input selection');
  return flags.every(value => !value);
}

export async function findStagedRelease(repository, { listArtifacts, getRun, matchesCandidate }) {
  for (let page = 1; ; page++) {
    const artifacts = await listArtifacts(page);
    for (const artifact of artifacts) {
      const source = artifact.workflow_run;
      if (artifact.name !== 'staging-verified' || artifact.expired !== false || source?.head_branch !== 'dev') continue;
      const run = await getRun(source.id);
      if (run.id !== source.id || run.head_sha !== source.head_sha || run.head_repository?.full_name !== repository ||
          run.path !== '.github/workflows/publish.yml' || !['push', 'workflow_dispatch'].includes(run.event) ||
          run.head_branch !== 'dev' ||
          run.status !== 'completed' || run.conclusion !== 'success') continue;
      if (await matchesCandidate(run.head_sha)) return { artifact, run };
    }
    if (artifacts.length < 100) break;
  }
  throw new Error('No successful staging verification matches this candidate. Verify it on dev, then rerun promotion.');
}

export async function smokeStaging(origin, config, request = fetch) {
  const base = new URL(origin);
  if (base.protocol !== 'https:' || base.origin !== origin) throw new Error('Expected the verified HTTPS app origin');
  const read = async path => {
    const response = await request(new URL(path, base), { redirect: 'error', signal: AbortSignal.timeout(20_000) });
    if (!response.ok) throw new Error('Staging ' + path + ' returned HTTP ' + response.status);
    return response;
  };
  if (!(await (await read('/')).text()).includes('id="root"')) throw new Error('Staging did not serve the web application');
  const live = await (await read('/api/app')).json();
  for (const key of ['name', 'layout', 'theme', 'permissionNamespace']) {
    if (live[key] !== config[key]) throw new Error('Staging /api/app differs at ' + key);
  }
  const page = await (await read('/api/v1/threads?space=public')).json();
  if (!Array.isArray(page.threads) || !(page.nextCursor === null || typeof page.nextCursor === 'string')) {
    throw new Error('Staging did not serve the public thread page');
  }
}

export function promotedManifest(options, receipt) {
  for (const key of ['repository', 'run', 'attempt', 'sha', 'tree']) {
    if (options[key] !== receipt[key]) throw new Error('Staging receipt differs at ' + key);
  }
  if (!options.org || !options.stagingOrg || options.org.toLowerCase() === options.stagingOrg.toLowerCase()) {
    throw new Error('Production and staging require distinct organizations');
  }
  const staging = deploymentTarget({ ...options, org: options.stagingOrg });
  return imageSpecs(deploymentTarget(options), manifestDigests(staging, receipt.manifest)).create;
}

async function main(command, env) {
  if (command === 'destination') {
    console.log(releaseDestination(env));
    return;
  }
  const repository = env.GITHUB_REPOSITORY;
  const sha = env.GITHUB_SHA;
  if (command === 'verify-hotfix') {
    const dev = execute('git', ['rev-parse', 'refs/remotes/origin/dev^{commit}']);
    requireHotfixIncluded(sha, dev);
    appendFileSync(env.GITHUB_STEP_SUMMARY, '\nVerified main hotfix `' + sha + '` is included in dev `' + dev + '`.\n');
    return;
  }
  const treeFor = commit => execute('git', ['rev-parse', commit + '^{tree}']);
  const directory = join(env.RUNNER_TEMP, 'chrono-cd');
  const receiptFile = join(directory, 'staging.json');
  const manifestFile = join(directory, 'app.json');
  const read = file => JSON.parse(readFileSync(file, 'utf8'));
  if (command === 'record') {
    await smokeStaging(env.STAGING_ORIGIN, read('app.config.json'));
    const manifest = read(manifestFile);
    const target = deploymentTarget({ repository, project: env.CD_PROJECT, app: env.CD_APP, org: env.CD_ORG });
    const digests = manifestDigests(target, manifest);
    writeFileSync(receiptFile, JSON.stringify({ repository, sha, tree: treeFor(sha), run: env.GITHUB_RUN_ID,
      attempt: env.GITHUB_RUN_ATTEMPT, origin: env.STAGING_ORIGIN, generation: env.STAGING_GENERATION, manifest }) + '\n');
    appendFileSync(env.GITHUB_STEP_SUMMARY, '\nStaging smoke checks passed at ' + env.STAGING_ORIGIN +
      ', generation ' + env.STAGING_GENERATION + '.\n\n- Web `' + digests.web + '`\n- API `' + digests.api + '`\n');
    return;
  }
  if (command === 'select') {
    const candidateTree = treeFor(sha);
    const api = async path => {
      const response = await fetch(env.GITHUB_API_URL + '/repos/' + repository + '/actions/' + path, {
        headers: { Authorization: 'Bearer ' + env.GH_TOKEN, Accept: 'application/vnd.github+json' },
        redirect: 'error', signal: AbortSignal.timeout(30_000),
      });
      if (!response.ok) throw new Error('GitHub Actions ' + path + ' HTTP ' + response.status);
      return response.json();
    };
    const { artifact, run } = await findStagedRelease(repository, {
      listArtifacts: async page => (await api('artifacts?name=staging-verified&per_page=100&page=' + page)).artifacts,
      getRun: id => api('runs/' + id),
      matchesCandidate: source => releaseInputsMatch(source, sha, candidateTree),
    });
    appendFileSync(env.GITHUB_OUTPUT, 'artifact=' + artifact.id + '\nrun=' + run.id + '\nattempt=' + run.run_attempt +
      '\nsha=' + run.head_sha + '\ntree=' + treeFor(run.head_sha) + '\n');
    return;
  }
  if (command !== 'promote') throw new Error('Usage: promotion.mjs destination|verify-hotfix|record|select|promote');
  const manifest = promotedManifest({ repository, project: env.CD_PROJECT, app: env.CD_APP, org: env.CD_ORG,
    stagingOrg: env.STAGING_CD_ORG, sha: env.SOURCE_SHA, tree: env.SOURCE_TREE,
    run: env.SOURCE_RUN, attempt: env.SOURCE_ATTEMPT }, read(receiptFile));
  writeFileSync(manifestFile, JSON.stringify(manifest) + '\n');
  appendFileSync(env.GITHUB_STEP_SUMMARY, '\nProduction candidate uses the images from [verified staging run](' + env.GITHUB_SERVER_URL +
    '/' + repository + '/actions/runs/' + env.SOURCE_RUN + '/attempts/' + env.SOURCE_ATTEMPT + '), commit `' +
    env.SOURCE_SHA + '`.\n');
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    await main(process.argv[2], process.env);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
