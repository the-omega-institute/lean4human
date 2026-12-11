import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';

const label = /^[a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?$/;
const reservedApps = new Set(['admin', 'api', 'www', 'chrono-cd', 'nyx', 'nyx-api', 'gateway']);
const organizationId = /^[a-f\d]{8}-(?:[a-f\d]{4}-){3}[a-f\d]{12}$/i;
// chrono-cd's registry parser permits one separator between alphanumeric groups.
const registryComponent = /^[a-z0-9]+(?:[._-][a-z0-9]+)*$/;
const hash = value => createHash('sha256').update(value).digest('hex').slice(0, 16);

export function deploymentTarget({ repository, project, app, org = '' }) {
  if (!label.test(project ?? '')) throw new Error('project must be a lowercase DNS label of 1 to 40 characters');
  if (!label.test(app ?? '') || reservedApps.has(app)) throw new Error('app must be a valid, unreserved app name');
  if (org && !organizationId.test(org)) throw new Error('org_id must be a NyxID organization UUID');
  if (!/^[a-z\d][a-z\d_-]*\/[a-z\d_.-]+$/i.test(repository ?? '')) {
    throw new Error('repository must use the GitHub owner/repo format');
  }
  const [owner, repo] = repository.toLowerCase().split('/');
  if (!registryComponent.test(owner)) throw new Error('Invalid GHCR owner name');
  // GitHub allows names (e.g. ".github") that are not OCI repository components.
  const packageName = registryComponent.test(repo) ? repo : 'app-' + hash(repo);
  const prefix = app.length > 36 || app.startsWith('tenant-') ? 'app-' + hash(app) : app;
  const path = 'api/v1/projects/' + project + '/apps/' + app;
  const scope = org ? '?org_id=' + org : '';
  return {
    imagePrefix: 'ghcr.io/' + owner + '/' + packageName,
    prefix, org, paths: { app: path + scope, status: path + '/status' + scope },
  };
}

export function serviceUpdate(target, kind, image) {
  const service = { image, replicas: kind === 'web' ? 2 : 3 };
  if (kind === 'api' && target.org) service.env = { NYXID_ORG_ID: target.org };
  return service;
}

export function imageSpecs(target, digests) {
  const create = { addons: { mongodb: {} }, services: {} };
  if (target.org) create.target_org_id = target.org;
  const update = { services: {} };
  for (const [kind, route, health] of [['web', '/', '/healthz'], ['api', '/api', '/api/healthz']]) {
    if (!/^sha256:[a-f\d]{64}$/.test(digests[kind] ?? '')) throw new Error(kind + ' requires a valid image digest');
    const name = target.prefix + '-' + kind;
    const image = target.imagePrefix + '-' + kind + '@' + digests[kind];
    const service = serviceUpdate(target, kind, image);
    create.services[name] = { ...service, port: 8080, routes: [route], health_path: health };
    if (kind === 'api') {
      update.services[name] = service.env ? { image, env: service.env } : { image };
      create.services[name].env = { ...service.env, MONGODB_MAX_POOL_SIZE: '8' };
      create.services[name].addon_env = { mongodb: { uri: 'MONGODB_URI', database: 'MONGODB_DATABASE' } };
    } else {
      update.services[name] = { ...service, autoscaling: null };
    }
  }
  return { create, update };
}

export function manifestDigests(target, manifest) {
  const digests = {};
  for (const kind of ['web', 'api']) {
    digests[kind] = manifest?.services?.[target.prefix + '-' + kind]?.image?.split('@')[1];
  }
  if (!isDeepStrictEqual(manifest, imageSpecs(target, digests).create)) {
    throw new Error('The build manifest does not match the target repository, app or organization');
  }
  return digests;
}

function main(command, env) {
  const target = deploymentTarget({
    repository: env.GITHUB_REPOSITORY, project: env.CD_PROJECT, app: env.CD_APP, org: env.CD_ORG,
  });
  if (command === 'prepare') {
    appendFileSync(env.GITHUB_OUTPUT, 'prefix=' + target.imagePrefix + '\n');
    return;
  }
  if (command !== 'manifest') throw new Error('usage: release.mjs prepare|manifest');

  const specs = imageSpecs(target, { web: env.WEB_DIGEST, api: env.API_DIGEST });
  const directory = join(env.RUNNER_TEMP, 'chrono-cd');
  mkdirSync(directory, { recursive: true });
  for (const [name, body] of [['app.json', specs.create], ['images.patch.json', specs.update]]) {
    writeFileSync(join(directory, name), JSON.stringify(body, null, 2) + '\n');
  }

  if (env.DEPLOY_ENVIRONMENT) {
    appendFileSync(env.GITHUB_STEP_SUMMARY, '\nGenerated the image manifests for ' + env.CD_PROJECT + ' / ' + env.CD_APP +
      '. See the deploy job in this run for the result.\n');
    return;
  }

  // The run-specific output directory also keeps different apps' manifests apart.
  const local = 'chrono-cd-' + env.GITHUB_RUN_ID + '-' + env.GITHUB_RUN_ATTEMPT;
  const artifact = 'chrono-cd-' + env.GITHUB_RUN_ATTEMPT;
  const request = "nyxid proxy request chrono-cd '" + target.paths.app + "'";
  const summary = [
    '## Deploy to ' + env.CD_PROJECT + ' / ' + env.CD_APP,
    '', 'Sign in to NyxID locally and download the manifests for this build.', '', '```sh',
    'nyxid login',
    'gh run download ' + env.GITHUB_RUN_ID + ' --repo ' + env.GITHUB_REPOSITORY + ' --name ' + artifact + ' --dir ' + local,
    '```', '', 'Create the app', '', '```sh',
    request + " --method PUT --header 'If-Match:0' --data @" + local + '/app.json --output json',
    '```', '', 'Update both images and preserve the API capacity settings', '', '```sh',
    request + ' --method PATCH --data @' + local + '/images.patch.json --output json',
    '```', '', 'Check the cluster status. The create or update response contains the app address in the `url` field.', '', '```sh',
    "nyxid proxy request chrono-cd '" + target.paths.status + "' --output json", '```', '',
  ];
  appendFileSync(env.GITHUB_STEP_SUMMARY, summary.join('\n'));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv[2], process.env);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
