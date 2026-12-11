import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { deploymentTarget, imageSpecs, manifestDigests } from './release.mjs';

const oid = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;
const execute = (file, args) => execFileSync(file, args, { encoding: 'utf8' }).trim();

export function releaseDestination(env) {
  const { GITHUB_EVENT_NAME: event, GITHUB_REF: ref, CD_PROJECT: project, CD_APP: app,
    PRODUCTION_ORG: prod = '', STAGING_ORG: stage = '', MANUAL_ORG: manualOrg = '' } = env;
  if (event === 'pull_request' && env.GITHUB_BASE_REF === 'main' && (project || app || prod || stage)) {
    return 'production-pr';
  }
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

export function mainRelease(repository, pr) {
  if (pr.base?.ref !== 'main' || pr.base.repo?.full_name !== repository || pr.head?.repo?.full_name !== repository ||
      !oid.test(pr.base.sha) || !oid.test(pr.head.sha)) throw new Error('Expected a release PR within this repository into main');
  if (pr.head.ref === 'release/current') return 'batch';
  if (/^hotfix\/.+/.test(pr.head.ref)) return 'single';
  throw new Error('Open the production PR from release/current or hotfix/<change>');
}

export function mergedMainPull(repository, candidate, pulls) {
  const merged = pulls.filter(pr => pr.merged_at && pr.merge_commit_sha === candidate &&
    pr.base?.repo?.full_name === repository && pr.base.ref === 'main');
  if (merged.length !== 1) throw new Error('Expected one merged main PR at ' + candidate);
  return merged[0];
}

function hotfixIncluded(candidate, dev, mainBase, invoke) {
  if (![candidate, dev, mainBase].every(rev => oid.test(rev))) throw new Error('Invalid hotfix, dev or main base revision');
  // Use the PR base before the fix, including for a cherry-pick or a later revert on dev.
  const base = invoke('git', ['merge-base', mainBase, dev]);
  const devTree = invoke('git', ['rev-parse', dev + '^{tree}']);
  try {
    return invoke('git', ['merge-tree', '--write-tree', '--merge-base=' + base, dev, candidate]) === devTree;
  } catch (error) {
    if (error.status === 1) return false;
    throw error;
  }
}

export function requireHotfixIncluded(candidate, dev, mainBase, invoke = execute) {
  if (!hotfixIncluded(candidate, dev, mainBase, invoke)) {
    throw new Error('Sync the main hotfix into dev before deploying ' + candidate);
  }
}

export function stagingMatches(mode, pr, candidate, candidateTree, source, invoke = execute) {
  if (mode === 'single') return hotfixIncluded(candidate, source, pr.base.sha, invoke);
  return source === pr.head.sha && releaseInputsMatch(source, candidate, candidateTree, invoke);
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
    requireHotfixIncluded(sha, dev, env.MAIN_BASE);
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
      const response = await fetch(env.GITHUB_API_URL + '/repos/' + repository + '/' + path, {
        headers: { Authorization: 'Bearer ' + env.GH_TOKEN, Accept: 'application/vnd.github+json' },
        redirect: 'error', signal: AbortSignal.timeout(30_000),
      });
      if (!response.ok) throw new Error('GitHub Actions ' + path + ' HTTP ' + response.status);
      return response.json();
    };
    let pr;
    if (env.GITHUB_EVENT_NAME === 'pull_request') {
      pr = read(env.GITHUB_EVENT_PATH).pull_request;
      if (execute('git', ['rev-parse', sha + '^2']) !== pr.head.sha ||
          execute('git', ['rev-parse', sha + '^1']) !== pr.base.sha) throw new Error('PR merge parents changed');
    } else {
      pr = mergedMainPull(repository, sha, await api('commits/' + sha + '/pulls?per_page=100'));
    }
    const mode = mainRelease(repository, pr);
    if (mode === 'single') {
      requireHotfixIncluded(sha, execute('git', ['rev-parse', 'refs/remotes/origin/dev^{commit}']), pr.base.sha);
    }
    const { artifact, run } = await findStagedRelease(repository, {
      listArtifacts: async page => (await api('actions/artifacts?name=staging-verified&per_page=100&page=' + page)).artifacts,
      getRun: id => api('actions/runs/' + id),
      matchesCandidate: source => stagingMatches(mode, pr, sha, candidateTree, source),
    });
    appendFileSync(env.GITHUB_OUTPUT, 'mode=' + mode + '\nbase=' + pr.base.sha + '\nartifact=' + artifact.id +
      '\nrun=' + run.id + '\nattempt=' + run.run_attempt + '\nsha=' + run.head_sha + '\ntree=' + treeFor(run.head_sha) + '\n');
    return;
  }
  if (command !== 'verify-receipt') throw new Error('Usage: promotion.mjs destination|verify-hotfix|record|select|verify-receipt');
  const options = { repository, project: env.CD_PROJECT, app: env.CD_APP, org: env.CD_ORG,
    stagingOrg: env.STAGING_CD_ORG, sha: env.SOURCE_SHA, tree: env.SOURCE_TREE,
    run: env.SOURCE_RUN, attempt: env.SOURCE_ATTEMPT };
  const manifest = promotedManifest(options, read(receiptFile));
  const digests = manifestDigests(deploymentTarget(options), manifest);
  appendFileSync(env.GITHUB_OUTPUT, 'web=' + digests.web + '\napi=' + digests.api + '\n');
  appendFileSync(env.GITHUB_STEP_SUMMARY, '\nVerified [staging run](' + env.GITHUB_SERVER_URL +
    '/' + repository + '/actions/runs/' + options.run + '/attempts/' + options.attempt + '), commit `' +
    options.sha + '`.\n');

}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    await main(process.argv[2], process.env);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
