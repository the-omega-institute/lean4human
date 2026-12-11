import { appendFileSync, readFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { deploymentTarget, manifestDigests, serviceUpdate } from './release.mjs';
import { appIdentity, integer, policy } from './policy.mjs';

const proxy = 'https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/';
// Use the eight-minute rollout observation window published by chrono-cd.
const rolloutDelay = 480_000;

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

function capacityMatches(live, expected) {
  return live?.replicas === expected.replicas
    && isDeepStrictEqual(live?.autoscaling ?? null, expected.autoscaling ?? null)
    && (!expected.autoscaling || isDeepStrictEqual(live.resources, expected.resources));
}

export function updateSpec(current, services) {
  const spec = structuredClone(current.spec);
  for (const [name, { image, env, replicas }] of Object.entries(services)) {
    const live = spec?.services?.[name];
    if (live?.image?.split(/[:@]/)[0] !== image.split(/[:@]/)[0]) {
      throw new Error('Cannot deploy ' + name + ' because its image belongs to a different repository');
    }
    live.image = image;
    // The release manifest binds exactly <prefix>-web and <prefix>-api.
    if (name.endsWith('-api') && live.autoscaling) {
      delete live.replicas;
    } else {
      live.replicas = replicas;
      delete live.autoscaling;
    }
    if (!organizationMatches(live, env)) live.env = { ...live.env, ...env };
  }
  // image_digest is the registry observation on a GET, not part of the writable spec.
  for (const service of Object.values(spec.services)) delete service.image_digest;
  return spec;
}

function requiredReplicas(name, spec, service) {
  const scale = spec.autoscaling;
  if (!scale) return spec.replicas;
  const observed = service?.autoscaler;
  if (observed?.found !== true || observed.engine !== (scale.metric ? 'keda' : undefined)
      || observed.min_replicas !== scale.min_replicas
      || observed.max_replicas !== scale.max_replicas || !Number.isSafeInteger(observed.desired_replicas)
      || observed.desired_replicas < scale.min_replicas || observed.desired_replicas > scale.max_replicas) {
    throw new Error(name + ' live autoscaler has no confirmed target in the configured range');
  }
  return observed.desired_replicas;
}

function verifyStatus(status, services, spec) {
  if (!policy.route_serving(status?.phase === 'ready', status?.route?.serving === true)) {
    throw new Error('Deployment verification failed with cluster phase ' + (status?.phase ?? 'unknown') +
      ', route.serving=' + String(status?.route?.serving));
  }
  for (const [name, { image }] of Object.entries(services)) {
    const service = status.services?.[name];
    const replicas = requiredReplicas(name, spec.services[name], service);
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
  request = fetch, pause = delay, report = () => {},
} = {}) {
  const target = deploymentTarget(options);
  const digests = manifestDigests(target, manifest);
  const services = {};
  for (const kind of Object.keys(digests)) {
    const name = target.prefix + '-' + kind;
    services[name] = serviceUpdate(target, kind, manifest.services[name].image);
  }
  if (!options.key) throw new Error('Missing CHRONO_CD_API_KEY');

  const verifyOnly = options.verifyGeneration !== undefined;
  const expectedGeneration = Number(options.verifyGeneration);
  if (verifyOnly && (!Number.isSafeInteger(expectedGeneration) || expectedGeneration < 1 ||
      String(expectedGeneration) !== options.verifyGeneration)) {
    throw new Error('CD_VERIFY_GENERATION must be a positive decimal safe integer');
  }

  async function roll(current, desired, spec, wait) {
    let applied = current;
    if (!verifyOnly) {
      const matches = current ? Object.entries(desired).map(([name, { image, env }]) => {
        const live = current.spec.services[name];
        return live.image === image && capacityMatches(live, spec.services[name]) && organizationMatches(live, env);
      }) : [];
      if (policy.apply(Boolean(current), matches[0] ?? false, matches[1] ?? true)) {
        const generation = current?.generation ?? 0;
        applied = await call(target.paths.app, { method: 'PUT', body: spec, generation });
        checkIdentity(applied, options);
        if (!policy.next_generation(integer(generation), integer(applied.generation))) throw new Error('The PUT response returned an unexpected generation for this update');
        report('chrono-cd accepted generation ' + applied.generation + '. Deployment verification starts in ' + wait / 60_000 + ' minutes.');
        await pause(wait);
      }
    }
    report('Reading cluster status at ' + target.paths.status + ', generation ' + applied.generation);
    const status = await call(target.paths.status);
    const actual = await call(target.paths.app);
    checkIdentity(actual, options);
    if (!policy.same_rollout(integer(applied.generation), integer(actual.generation), actual.owner === applied.owner)) {
      throw new Error('The target app changed during deployment verification');
    }
    for (const [name, { image, env }] of Object.entries(desired)) {
      const live = actual.spec?.services?.[name];
      if (!capacityMatches(live, spec.services[name])) throw new Error(name + ' live replicas or autoscaling capacity differ from the requested spec');
      if (!organizationMatches(live, env)) {
        throw new Error(name + ' 的 NYXID_ORG_ID 与部署组织不符');
      }
      if (!policy.live_image(live?.image === image, live?.image_digest === image.split('@')[1])) {
        throw new Error(name + ' has a live image reference or digest that differs from this build');
      }
    }
    if (status?.phase === 'progressing') {
      const pending = new Error('Deployment pending for generation ' + actual.generation +
        '. Keep this run’s app.json. After a completion signal, verify the original artifact with ' +
        'CD_VERIFY_GENERATION=' + actual.generation + ' node infra/chrono-cd/deploy.mjs app.json');
      pending.code = 'ROLLOUT_PENDING';
      pending.generation = actual.generation;
      throw pending;
    }
    verifyStatus(status, desired, spec);
    return { actual, status };
  }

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

  let current = await call(target.paths.app, { allowMissing: !verifyOnly });
  if (verifyOnly && current?.generation !== expectedGeneration) {
    throw new Error('The target app changed since generation ' + expectedGeneration + ' was accepted');
  }
  let wait = rolloutDelay;
  let spec = manifest;
  if (current) {
    checkIdentity(current, options);
    spec = updateSpec(current, services);
  }
  const { actual, status } = await roll(current, services, spec, wait);
  const url = new URL(actual.url);
  if (url.protocol !== 'https:') throw new Error('chrono-cd returned an invalid app URL');
  return { project: actual.project, app: actual.name, generation: actual.generation,
    revision: actual.revision, url: url.origin, status: status.phase };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const env = process.env;
    const result = await deploy({
      repository: env.GITHUB_REPOSITORY, project: env.CD_PROJECT, app: env.CD_APP,
      org: env.CD_ORG, key: env.CHRONO_CD_API_KEY, verifyGeneration: env.CD_VERIFY_GENERATION,
    }, JSON.parse(readFileSync(process.argv[2], 'utf8')), { report: console.log });
    console.log(JSON.stringify(result));
    if (env.GITHUB_OUTPUT) appendFileSync(env.GITHUB_OUTPUT, 'url=' + result.url + '\ngeneration=' + result.generation + '\n');
    if (env.GITHUB_STEP_SUMMARY) appendFileSync(env.GITHUB_STEP_SUMMARY,
      '\n## Deployment complete\n\n[' + result.app + '](' + result.url + ') · generation ' +
        result.generation + ' · revision ' + result.revision + '\n');
  } catch (error) {
    console.error(error.message);
    process.exitCode = error.code === 'ROLLOUT_PENDING' ? 75 : 1;
  }
}
