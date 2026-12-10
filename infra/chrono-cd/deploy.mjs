import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { deploymentTarget, imageSpecs, manifestDigests } from './release.mjs';
import { appIdentity, integer, policy } from './policy.mjs';

const proxy = 'https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/';
// Give the cluster one propagation window before the single status read. A slow rollout
// remains pending and can be verified by rerunning this same release artifact.
const rolloutDelay = 60_000;

// These are the two managed API digests observed before the migration.
export const legacyReplayDigests = [
  'sha256:1e7f1a55b24d516c7934168e53b5f06265a54ed39121475f799ba26c626e3083',
  'sha256:241859d7792e816bce6b65273bc3c010c089b6227a20a1894ec0e48c2d5eec60',
];
export const bridgeReplayDigest = 'sha256:660de5ea671176f9fcbd5ee49f2db47b08774f752e940e5682beecc8edc54cda';

export function imageReplayFormat(image, run = execFileSync) {
  const output = run('skopeo', ['inspect', '--config', 'docker://' + image], {
    encoding: 'utf8', timeout: 60_000,
  });
  return JSON.parse(output).config?.Labels?.['org.lean4human.replay-format'];
}

function checkIdentity(view, options) {
  if (!appIdentity(view, options)) {
    throw new Error('chrono-cd returned an unexpected app identity or generation');
  }
}

function organizationMatches(live, desired) {
  if (!desired) return true;
  const publisher = live?.env?.L4H_PUBLISHER_ORG_ID;
  if (publisher !== undefined && publisher !== desired.NYXID_ORG_ID) {
    throw new Error('L4H_PUBLISHER_ORG_ID differs from the deployment organization');
  }
  // Lean4Human accepts its publisher binding when the generic setting is absent.
  return (live?.env?.NYXID_ORG_ID ?? publisher) === desired.NYXID_ORG_ID;
}

function fixedReplicasMatch(live, replicas) {
  return live?.replicas === replicas && !live.autoscaling;
}

export function updateSpec(current, services, imagesOnly = false) {
  const spec = structuredClone(current.spec);
  for (const [name, { image, env, replicas }] of Object.entries(services)) {
    const live = spec?.services?.[name];
    if (live?.image?.split(/[:@]/)[0] !== image.split(/[:@]/)[0]) {
      throw new Error('Cannot deploy ' + name + ' because its image belongs to a different repository');
    }
    live.image = image;
    if (!imagesOnly) {
      live.replicas = replicas;
      delete live.autoscaling;
      if (!organizationMatches(live, env)) live.env = { ...live.env, ...env };
    }
  }
  // image_digest is the registry observation on a GET, not part of the writable spec.
  for (const service of Object.values(spec.services)) delete service.image_digest;
  return spec;
}

function verifyStatus(status, services) {
  if (!policy.route_serving(status?.phase === 'ready', status?.route?.serving === true)) {
    throw new Error('Deployment verification failed with cluster phase ' + (status?.phase ?? 'unknown') +
      ', route.serving=' + String(status?.route?.serving));
  }
  for (const [name, { image, replicas }] of Object.entries(services)) {
    const service = status.services?.[name];
    const required = BigInt(replicas);
    // During a rolling update the observed total can include a retiring pod.
    if (integer(service?.replicas) < required) {
      throw new Error(name + ' replicas: expected at least ' + replicas + ', observed ' + service?.replicas);
    }
    const digest = image.split('@')[1];
    const readyPods = service?.pods?.filter(pod => pod.ready === true) ?? [];
    const allDigests = readyPods.every(pod => {
      const running = pod.app_container?.image_id;
      return policy.pod_digest(running === digest, Boolean(running?.endsWith('@' + digest)),
        Boolean(running?.endsWith('://' + digest)));
    });
    if (!policy.service_replicas(service?.phase === 'ready', required,
        integer(service?.ready) >= required, integer(service?.updated) >= required,
        BigInt(readyPods.length), allDigests)) {
      throw new Error(name + ' has too few ready replicas running the requested image');
    }
  }
}

export async function deploy(options, manifest, {
  request = fetch, pause = delay, report = () => {}, replayFormat = imageReplayFormat,
} = {}) {
  const target = deploymentTarget(options);
  const services = imageSpecs(target, manifestDigests(target, manifest)).update.services;
  if (!options.key) throw new Error('Missing CHRONO_CD_API_KEY');

  async function call(path, { method = 'GET', body, generation, allowMissing = false } = {}) {
    const headers = { 'X-API-Key': options.key, 'Accept': 'application/json' };
    if (body) {
      headers['Content-Type'] = 'application/json';
      headers['If-Match'] = String(generation);
    }
    const response = await request(proxy + path, {
      method, headers, body: body && JSON.stringify(body),
      redirect: 'error', signal: AbortSignal.timeout(60_000),
    });
    if (!response.ok) {
      const error = await response.json().catch(() => ({}));
      if (policy.missing(allowMissing, response.status, error?.error === 'app_not_found')) return null;
      const code = /^[a-z_]{1,64}$/.test(error?.error) ? ' ' + error.error : '';
      throw new Error('chrono-cd ' + method + ' ' + path + ' HTTP ' + response.status + code);
    }
    return response.json();
  }

  const apiName = target.prefix + '-api';
  async function roll(current, desired, drain = false) {
    let spec = structuredClone(manifest);
    if (current) {
      checkIdentity(current, options);
      spec = updateSpec(current, desired, drain);
    }
    const matches = current ? Object.entries(desired).map(([name, { image, env, replicas }]) => {
      const live = current.spec.services[name];
      return live.image === image && fixedReplicasMatch(live, replicas) && organizationMatches(live, env);
    }) : [];
    let applied = current;
    if (policy.apply(Boolean(current), matches[0] ?? false, matches[1] ?? true)) {
      const generation = current?.generation ?? 0;
      applied = await call(target.paths.app, { method: 'PUT', body: spec, generation });
      checkIdentity(applied, options);
      if (!policy.next_generation(integer(generation), integer(applied.generation))) throw new Error('The PUT response returned an unexpected generation for this update');
      report('chrono-cd accepted generation ' + applied.generation + '. Deployment verification starts in 60 seconds.');
      await pause(rolloutDelay);
    }
    report('Reading cluster status at ' + target.paths.status + ', generation ' + applied.generation);
    const status = await call(target.paths.status);
    verifyStatus(status, desired);
    if (drain) {
      const api = desired[apiName];
      const apiStatus = status.services[apiName];
      // A terminating pod can still finish a claim after losing readiness.
      if (apiStatus.replicas !== api.replicas || apiStatus.pods.length !== api.replicas ||
          apiStatus.pods.some(pod => !pod.ready)) {
        throw new Error('Waiting for all previous API pods to exit before completing replay migration');
      }
    }
    const actual = await call(target.paths.app);
    checkIdentity(actual, options);
    if (!policy.same_rollout(integer(applied.generation), integer(actual.generation), actual.owner === applied.owner)) {
      throw new Error('The target app changed during deployment verification');
    }
    for (const [name, { image, env, replicas }] of Object.entries(desired)) {
      const live = actual.spec?.services?.[name];
      if (!fixedReplicasMatch(live, replicas)) throw new Error(name + ' live replicas differ from the requested count');
      if (!organizationMatches(live, env)) {
        throw new Error(name + ' 的 NYXID_ORG_ID 与部署组织不符');
      }
      if (!policy.live_image(live?.image === image, live?.image_digest === image.split('@')[1])) {
        throw new Error(name + ' has a live image reference or digest that differs from this build');
      }
    }
    return { actual, phase: status.phase };
  }

  const apiImage = target.imagePrefix + '-api';
  if (replayFormat(services[apiName].image) !== 'keyed-v2') {
    throw new Error('The target API digest does not declare keyed-v2 replay storage');
  }
  let current = await call(target.paths.app, { allowMissing: true });
  if (current) {
    checkIdentity(current, options);
    const live = current.spec?.services?.[apiName];
    const digest = live?.image_digest;
    if (live?.image?.split(/[:@]/)[0] !== apiImage || !/^sha256:[a-f\d]{64}$/.test(digest)) {
      throw new Error('The current API requires a verified digest in the target registry');
    }
    if (digest !== services[apiName].image.split('@')[1]) {
      const legacy = legacyReplayDigests.includes(digest);
      const transition = legacy ? bridgeReplayDigest : digest;
      const image = apiImage + '@' + transition;
      const format = replayFormat(image);
      if (format === 'bridge-v2') {
        // Keep the current web image during the API-only transition, including on retry.
        if (!Number.isSafeInteger(live.replicas) || live.replicas < 1 || live.autoscaling) {
          throw new Error('The API needs a fixed replica count to verify the bridge rollout');
        }
        const staged = await roll(current, { [apiName]: { image, replicas: live.replicas } }, true);
        report('All API pods run the dual-claim verifier. Allowing old assertions to expire for 66 seconds.');
        await pause(66_000);
        current = staged.actual;
      } else if (legacy || format !== 'keyed-v2') {
        throw new Error('The API replay format for the observed image prevents automatic migration: ' + image);
      }
    }
  }
  const { actual, phase } = await roll(current, services);
  const url = new URL(actual.url);
  if (url.protocol !== 'https:') throw new Error('chrono-cd returned an invalid app URL');
  return { project: actual.project, app: actual.name, generation: actual.generation,
    revision: actual.revision, url: url.origin, status: phase };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const env = process.env;
    const result = await deploy({
      repository: env.GITHUB_REPOSITORY, project: env.CD_PROJECT, app: env.CD_APP,
      org: env.CD_ORG, key: env.CHRONO_CD_API_KEY,
    }, JSON.parse(readFileSync(process.argv[2], 'utf8')), { report: console.log });
    console.log(JSON.stringify(result));
    if (env.GITHUB_OUTPUT) appendFileSync(env.GITHUB_OUTPUT, 'url=' + result.url + '\ngeneration=' + result.generation + '\n');
    if (env.GITHUB_STEP_SUMMARY) appendFileSync(env.GITHUB_STEP_SUMMARY,
      '\n## Deployment complete\n\n[' + result.app + '](' + result.url + ') · generation ' +
        result.generation + ' · revision ' + result.revision + '\n');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
