import assert from 'node:assert/strict';
import test from 'node:test';
import { bridgeReplayDigest, deploy, imageReplayFormat, legacyReplayDigests } from './deploy.mjs';
import { deploymentTarget, imageSpecs } from './release.mjs';

const options = { repository: 'org/demo', project: 'apps', app: 'demo', org: '', key: 'test-only' };
const target = deploymentTarget(options);
const digests = { web: 'sha256:' + 'a'.repeat(64), api: 'sha256:' + 'b'.repeat(64) };
const manifest = imageSpecs(target, digests).create;
const applied = {
  project: 'apps', name: 'demo', owner: 'user', owner_type: 'person', generation: 3, revision: 2,
  url: 'https://demo-test.apps.nyxid.ai',
  spec: { services: Object.fromEntries(Object.entries(manifest.services).map(([name, spec]) => [
    name, { ...spec, image_digest: spec.image.split('@')[1] },
  ])) },
};
const status = {
  phase: 'ready', route: { serving: true },
  services: Object.fromEntries(Object.entries(manifest.services).map(([name, spec]) => [
    name, { phase: 'ready', replicas: spec.replicas, ready: spec.replicas, available: spec.replicas, updated: spec.replicas,
      pods: Array.from({ length: spec.replicas }, () => ({ ready: true, app_container: { image_id: spec.image } })) },
  ])),
};
const notFound = [404, { error: 'app_not_found', error_code: 13000 }];

function transport(replies) {
  const calls = [];
  return { calls, replayFormat: image => image.endsWith('@' + bridgeReplayDigest) ? 'bridge-v2' : 'keyed-v2', request: async (url, init) => {
    calls.push({ url, ...init });
    assert.ok(replies.length, 'unexpected request');
    const [code, body] = replies.shift();
    return Response.json(body, { status: code });
  }, pause: async () => {} };
}

test('creates only on explicit app absence and verifies the serving pods and generations', async () => {
  const fresh = { ...applied, generation: 1, revision: 1 };
  const io = transport([notFound, [201, fresh], [200, status], [200, fresh]]);
  const result = await deploy(options, manifest, io);
  assert.equal(result.url, fresh.url);
  assert.equal(result.generation, 1);
  assert.deepEqual(io.calls.map(c => [c.method, c.url]), [
    ['GET', 'https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/' + target.paths.app],
    ['PUT', 'https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/' + target.paths.app],
    ['GET', 'https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/' + target.paths.status],
    ['GET', 'https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/' + target.paths.app],
  ]);
  assert.equal(io.calls[1].headers['If-Match'], '0');
  const created = structuredClone(manifest);
  assert.deepEqual(JSON.parse(io.calls[1].body), created);
  for (const call of io.calls) {
    assert.equal(call.headers['X-API-Key'], options.key);
    assert.equal(call.redirect, 'error');
  }
});

test('organization update repairs the API owner even with current images and preserves other settings', async () => {
  const org = '90ab1301-7d51-4c03-810f-5d65291eeb03';
  const orgManifest = imageSpecs(deploymentTarget({ ...options, org }), digests).create;
  const latest = { ...structuredClone(applied), owner: org, owner_type: 'org' };
  latest.spec.services['demo-api'].env = { MONGODB_MAX_POOL_SIZE: '12', NYXID_ORG_ID: org };
  const before = structuredClone(latest);
  before.generation = 2;
  before.spec.services['demo-api'].env = { MONGODB_MAX_POOL_SIZE: '12' };
  before.spec.services.worker = { image: 'ghcr.io/team/worker:v1', image_digest: digests.web };
  const io = transport([[200, before], [200, latest], [200, status], [200, latest]]);
  await deploy({ ...options, org }, orgManifest, io);
  const body = JSON.parse(io.calls[1].body);
  assert.equal(io.calls[1].headers['If-Match'], '2');
  assert.equal(body.services['demo-api'].image, manifest.services['demo-api'].image);
  assert.deepEqual(body.services['demo-api'].env, { MONGODB_MAX_POOL_SIZE: '12', NYXID_ORG_ID: org });
  assert.deepEqual(body.services.worker, { image: 'ghcr.io/team/worker:v1' });
  assert.ok(io.calls.every(c => c.url.endsWith('?org_id=' + org)));
  const retry = transport([[200, latest], [200, status], [200, latest]]);
  await deploy({ ...options, org }, orgManifest, retry);
  assert.deepEqual(retry.calls.map(c => c.method), ['GET', 'GET', 'GET']);
  const wrong = structuredClone(latest);
  delete wrong.spec.services['demo-api'].env.NYXID_ORG_ID;
  const dropped = transport([[200, before], [200, latest], [200, status], [200, wrong]]);
  await assert.rejects(deploy({ ...options, org }, orgManifest, dropped), /NYXID_ORG_ID/);
});

test('publishing deployments keep an equivalent publisher binding through image updates and retries', async () => {
  const org = '90ab1301-7d51-4c03-810f-5d65291eeb03';
  const orgOptions = { ...options, org };
  const orgManifest = imageSpecs(deploymentTarget(orgOptions), digests).create;
  const latest = { ...structuredClone(applied), owner: org, owner_type: 'org' };
  const env = { CUSTOM: 'yes', L4H_PUBLISHER_ORG_ID: org };
  latest.spec.services['demo-api'].env = env;
  const before = structuredClone(latest);
  before.generation--;
  before.spec.services['demo-api'].image = 'ghcr.io/org/demo-api:v1';
  const io = transport([[200, before], [200, latest], [200, status], [200, latest]]);
  await deploy(orgOptions, orgManifest, io);
  assert.deepEqual(JSON.parse(io.calls[1].body).services['demo-api'].env, env);
  const retry = transport([[200, latest], [200, status], [200, latest]]);
  await deploy(orgOptions, orgManifest, retry);
  assert.deepEqual(retry.calls.map(c => c.method), ['GET', 'GET', 'GET']);

  before.spec.services['demo-api'].env.L4H_PUBLISHER_ORG_ID = 'another-org';
  const conflict = transport([[200, before]]);
  await assert.rejects(deploy(orgOptions, orgManifest, conflict), /L4H_PUBLISHER_ORG_ID/);
  assert.deepEqual(conflict.calls.map(c => c.method), ['GET']);
});

test('a slow apply reads status once after the eight-minute observation window', async () => {
  const fresh = { ...applied, generation: 1 };
  let elapsed = 0;
  const io = transport([notFound, [201, fresh], [200, status], [200, fresh]]);
  const result = await deploy(options, manifest, { ...io,
    pause: async ms => { elapsed += ms; },
    request: (url, init) => {
      if (url.endsWith(target.paths.status)) {
        assert.equal(elapsed, 480_000);
      }
      return io.request(url, init);
    },
  });
  assert.equal(result.generation, 1);
  assert.deepEqual(io.calls.map(call => call.method), ['GET', 'PUT', 'GET', 'GET']);
});

test('pending preserves the artifact and generation and terminal errors stay distinct', async () => {
  for (const phase of ['progressing', 'degraded', 'error', 'deleting']) {
    const io = transport([[200, applied], [200, { ...status, phase }], [200, applied]]);
    await assert.rejects(deploy(options, manifest, io), error => {
      if (phase === 'progressing') {
        assert.equal(error.code, 'ROLLOUT_PENDING');
        assert.match(error.message, /CD_VERIFY_GENERATION=3/);
        assert.match(error.message, /app.json/);
      } else {
        assert.notEqual(error.code, 'ROLLOUT_PENDING');
        assert.ok(error.message.includes(phase));
      }
      return true;
    });
    assert.deepEqual(io.calls.map(call => call.method), ['GET', 'GET', 'GET']);
  }
});

test('verify-only binds a canonical generation, never writes and detects supersession', async () => {
  const verify = { ...options, verifyGeneration: '3' };
  const success = transport([[200, applied], [200, status], [200, applied]]);
  assert.equal((await deploy(verify, manifest, { ...success, pause: assert.fail })).generation, 3);
  assert.deepEqual(success.calls.map(call => call.method), ['GET', 'GET', 'GET']);
  for (const invalid of ['', '0', '-1', '03', '3.0', ' 3', '3e0', '9007199254740992']) {
    const io = transport([]);
    await assert.rejects(deploy({ ...verify, verifyGeneration: invalid }, manifest, io), /CD_VERIFY_GENERATION/);
    assert.deepEqual(io.calls, []);
  }
  for (const first of [notFound, [200, { ...applied, generation: 4 }]]) {
    const io = transport([first]);
    await assert.rejects(deploy(verify, manifest, io));
    assert.deepEqual(io.calls.map(call => call.method), ['GET']);
  }
  const wrong = structuredClone(applied);
  wrong.spec.services['demo-api'].image = 'ghcr.io/org/demo-api@' + digests.web;
  const mismatch = transport([[200, wrong], [200, status], [200, wrong]]);
  await assert.rejects(deploy(verify, manifest, mismatch), /image/);
  assert.ok(mismatch.calls.every(call => call.method === 'GET'));
  for (const changed of [{ ...applied, generation: 4 }, { ...applied, owner: 'other' }]) {
    const race = transport([[200, applied], [200, { ...status, phase: 'progressing' }], [200, changed]]);
    await assert.rejects(deploy(verify, manifest, race), /target app changed/);
  }
});

test('concurrent generation checks isolate superseded and ready observations', async () => {
  const verify = { ...options, verifyGeneration: String(applied.generation) };
  const operations = Array.from({ length: 32 }, (_, index) => {
    const changed = index % 2 === 1;
    const final = changed ? { ...applied, generation: applied.generation + 1 } : applied;
    const io = transport([[200, applied], [200, status], [200, final]]);
    return { changed, io, result: deploy(verify, manifest, { ...io, pause: assert.fail }) };
  });
  const results = await Promise.allSettled(operations.map(operation => operation.result));
  for (const [index, { changed, io }] of operations.entries()) {
    assert.deepEqual(io.calls.map(call => call.method), ['GET', 'GET', 'GET']);
    const result = results[index];
    if (changed) {
      assert.equal(result.status, 'rejected');
      assert.match(result.reason.message, /target app changed/);
    } else {
      assert.equal(result.status, 'fulfilled');
      assert.equal(result.value.generation, applied.generation);
    }
  }
});

test('identical desired release can verify a previous write without sending a second PUT', async () => {
  const io = transport([[200, applied], [200, status], [200, applied]]);
  await deploy(options, manifest, io);
  assert.deepEqual(io.calls.map(call => call.method), ['GET', 'GET', 'GET']);
});

test('rejects edited artifacts, wrong owners or mismatched service packages', async () => {
  const changed = structuredClone(manifest);
  changed.services['demo-web'].image = 'ghcr.io/other/site@' + digests.web;
  const io = transport([]);
  await assert.rejects(deploy(options, changed, io));
  assert.equal(io.calls.length, 0);
  for (const current of [{ ...applied, owner_type: 'org' }, { ...applied, project: 'other' },
    { ...applied, spec: { services: changed.services } }]) {
    const mock = transport([[200, current]]);
    await assert.rejects(deploy(options, manifest, mock));
    assert.equal(mock.calls.length, 1);
  }
});

test('preserves uncertainty on service/proxy failures and never retries a write', async () => {
  for (const [reply, count] of [[[[404, { error: 'route' }]], 1], [[[403, {}]], 1],
    [[notFound, [409, { error: 'stale_generation' }]], 2]]) {
    const io = transport(reply);
    await assert.rejects(deploy(options, manifest, io));
    assert.equal(io.calls.length, count);
  }
});

test('a pending rollout or missing/old active pod is not verified', async () => {
  const old = structuredClone(status);
  old.services['demo-api'].pods[0].app_container.image_id = manifest.services['demo-web'].image;
  const empty = structuredClone(status);
  empty.services['demo-api'].pods = [];
  for (const incomplete of [{ ...status, phase: 'progressing' }, { ...status, route: { serving: false } }, old, empty]) {
    const io = transport([[200, applied], [200, incomplete], [200, applied]]);
    await assert.rejects(deploy(options, manifest, io));
    assert.equal(io.calls.length, 3);
  }
  const io = transport([[200, applied], [200, status], [200, { ...applied, generation: 4 }]]);
  await assert.rejects(deploy(options, manifest, io));
});

test('verifies the requested capacity during a rolling update with an extra API pod', async () => {
  const rolling = structuredClone(status);
  const api = rolling.services['demo-api'];
  api.replicas = 4;
  api.pods.push({ ready: false, app_container: { image_id: 'sha256:' + 'c'.repeat(64) } });

  const io = transport([[200, applied], [200, rolling], [200, applied]]);
  assert.equal((await deploy(options, manifest, io)).status, 'ready');
  assert.deepEqual(io.calls.map(call => call.method), ['GET', 'GET', 'GET']);
  const superseded = { ...applied, generation: applied.generation + 1 };
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, rolling], [200, superseded]])),
    /target app changed/);

  for (const field of ['replicas', 'ready', 'updated']) {
    const incomplete = structuredClone(rolling);
    incomplete.services['demo-api'][field] = 2;
    await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, incomplete], [200, applied]])), /replicas/);
  }

  api.pods[0].ready = false;
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, rolling], [200, applied]])), /replicas/);
  api.pods[0].ready = true;
  api.pods[3].ready = true;
  api.ready = 4;
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, rolling], [200, applied]])), /replicas/);
});

test('Web image updates preserve its autoscaler and verify all desired Web pods', async () => {
  const latest = structuredClone(applied);
  const web = latest.spec.services['demo-web'];
  const autoscaling = { min_replicas: 2, max_replicas: 6, cpu_utilization: 60 };
  delete web.replicas;
  web.autoscaling = autoscaling;
  web.resources = { cpu_request: '100m', cpu_limit: '400m' };
  const before = structuredClone(latest);
  before.generation--;
  before.spec.services['demo-web'].image = 'ghcr.io/org/demo-web:v1';
  const ready = structuredClone(status);
  const live = ready.services['demo-web'];
  live.autoscaler = { ...autoscaling, found: true, desired_replicas: 3, current_replicas: 3 };
  live.replicas = live.ready = live.updated = 3;
  live.pods.push(structuredClone(live.pods[0]));
  const io = transport([[200, before], [200, latest], [200, ready], [200, latest]]);
  await deploy(options, manifest, io);
  const written = JSON.parse(io.calls[1].body).services['demo-web'];
  assert.deepEqual(written.autoscaling, autoscaling);
  assert.deepEqual(written.resources, web.resources);
  assert.equal(written.replicas, undefined);
  for (const mode of [options, { ...options, verifyGeneration: String(latest.generation) }]) {
    const retry = transport([[200, latest], [200, ready], [200, latest]]);
    await deploy(mode, manifest, retry);
    assert.deepEqual(retry.calls.map(c => c.method), ['GET', 'GET', 'GET']);
  }
  live.pods.pop();
  await assert.rejects(deploy(options, manifest, transport([[200, latest], [200, ready], [200, latest]])), /replicas/);
});

test('API autoscaling survives image replacement, retry and generation verification', async () => {
  const latest = structuredClone(applied);
  const api = latest.spec.services['demo-api'];
  delete api.replicas;
  api.autoscaling = { min_replicas: 2, max_replicas: 5, cpu_utilization: 60 };
  api.resources = { cpu_request: '125m', cpu_limit: '500m' };
  const before = structuredClone(latest);
  before.generation--;
  const previous = 'sha256:' + 'c'.repeat(64);
  Object.assign(before.spec.services['demo-api'], { image: 'ghcr.io/org/demo-api@' + previous, image_digest: previous });
  const live = structuredClone(status);
  const service = live.services['demo-api'];
  service.autoscaler = { found: true, min_replicas: 2, max_replicas: 5, current_replicas: 2, desired_replicas: 2, cpu_utilization: 35 };
  Object.assign(service, { ready: 2, updated: 2, replicas: 2, pods: service.pods.slice(0, 2) });
  const update = transport([[200, before], [200, latest], [200, live], [200, latest]]);
  assert.equal((await deploy(options, manifest, update)).status, 'ready');
  const written = JSON.parse(update.calls[1].body).services['demo-api'];
  assert.equal(written.replicas, undefined);
  assert.deepEqual(written.autoscaling, api.autoscaling);
  assert.deepEqual(written.resources, api.resources);
  for (const mode of [options, { ...options, verifyGeneration: String(latest.generation) }]) {
    const retry = transport([[200, latest], [200, live], [200, latest]]);
    assert.equal((await deploy(mode, manifest, retry)).generation, latest.generation);
    assert.deepEqual(retry.calls.map(c => c.method), ['GET', 'GET', 'GET']);
  }
  for (const change of [{ autoscaling: null, replicas: 3 }, { autoscaling: { ...api.autoscaling, cpu_utilization: 70 } }, { resources: {} }]) {
    const drift = structuredClone(latest);
    Object.assign(drift.spec.services['demo-api'], change);
    await assert.rejects(deploy(options, manifest, transport([[200, latest], [200, live], [200, drift]])), /capacity/);
  }
  for (const delta of [null, { found: false }, { engine: 'keda' }, { max_replicas: 4 }, { desired_replicas: 1 },
    { desired_replicas: 6 }, { desired_replicas: 2.5 }, { desired_replicas: 3 }]) {
    const wrong = structuredClone(live);
    const observed = wrong.services['demo-api'];
    observed.autoscaler = delta && { ...observed.autoscaler, ...delta };
    await assert.rejects(deploy(options, manifest, transport([[200, latest], [200, wrong], [200, latest]])), /autoscaler|replicas/);
  }
  const stale = structuredClone(live);
  stale.services['demo-api'].pods[0].app_container.image_id = previous;
  await assert.rejects(deploy(options, manifest, transport([[200, latest], [200, stale], [200, latest]])), /replicas/);
});

test('repairs scale drift with unchanged images and verifies cluster and spec independently', async () => {
  const before = structuredClone(applied);
  before.generation--;
  delete before.spec.services['demo-web'].replicas;
  before.spec.services['demo-api'].replicas = 1;

  const io = transport([[200, before], [200, applied], [200, status], [200, applied]]);
  await deploy(options, manifest, io);
  const { services } = JSON.parse(io.calls[1].body);
  assert.equal(io.calls[1].headers['If-Match'], '2');
  assert.equal(services['demo-web'].replicas, 2);
  assert.equal(services['demo-api'].replicas, 3);

  const stale = structuredClone(status);
  const api = stale.services['demo-api'];
  Object.assign(api, { replicas: 1, ready: 1, updated: 1, available: 1, pods: api.pods.slice(0, 1) });
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, stale], [200, applied]])), /replicas/);

  const missingPod = structuredClone(status);
  missingPod.services['demo-api'].pods.pop();
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, missingPod], [200, applied]])), /replicas/);

  const lost = structuredClone(applied);
  lost.spec.services['demo-api'].replicas = 1;
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, status], [200, lost]])), /replicas/);
});

test('uses only the API image to bridge a known legacy deployment, then verifies old assertions expired', async () => {
  const old = structuredClone(applied);
  const api = old.spec.services['demo-api'];
  api.image_digest = legacyReplayDigests[0];
  api.image = 'ghcr.io/org/demo-api@' + api.image_digest;
  api.env = { CUSTOM: 'retained' };
  const autoscaledLegacy = structuredClone(old);
  delete autoscaledLegacy.spec.services['demo-api'].replicas;
  autoscaledLegacy.spec.services['demo-api'].autoscaling = { min_replicas: 2, max_replicas: 5, cpu_utilization: 60 };
  const rejected = transport([[200, autoscaledLegacy]]);
  await assert.rejects(deploy(options, manifest, rejected), /fixed replica count/);
  assert.deepEqual(rejected.calls.map(c => c.method), ['GET']);

  const bridge = structuredClone(old);
  bridge.generation++;
  bridge.spec.services['demo-api'].image_digest = bridgeReplayDigest;
  bridge.spec.services['demo-api'].image = 'ghcr.io/org/demo-api@' + bridgeReplayDigest;
  const bridgeStatus = structuredClone(status);
  for (const pod of bridgeStatus.services['demo-api'].pods) {
    pod.app_container.image_id = bridge.spec.services['demo-api'].image;
  }
  const keyed = structuredClone(applied);
  keyed.spec.services['demo-api'].env = api.env;
  keyed.generation = bridge.generation + 1;
  const io = transport([[200, old], [200, bridge], [200, bridgeStatus], [200, bridge],
    [200, keyed], [200, status], [200, keyed]]);
  const waits = [];
  await deploy(options, manifest, { ...io, pause: async ms => waits.push(ms) });
  const writes = io.calls.filter(c => c.method === 'PUT');
  assert.deepEqual(writes.map(c => JSON.parse(c.body).services['demo-api'].image),
    [bridge.spec.services['demo-api'].image, keyed.spec.services['demo-api'].image]);
  for (const write of writes) assert.deepEqual(JSON.parse(write.body).services['demo-api'].env, api.env);
  assert.deepEqual(writes.map(c => c.headers['If-Match']), [String(old.generation), String(bridge.generation)]);
  assert.deepEqual(waits, [480_000, 66_000, 240_000]);

  const retiring = structuredClone(bridgeStatus);
  retiring.services['demo-api'].replicas++;
  retiring.services['demo-api'].pods.push({ ready: false });
  const partial = transport([[200, bridge], [200, retiring], [200, bridge]]);
  await assert.rejects(deploy(options, manifest, partial), /previous API pods/);
  assert.deepEqual(partial.calls.map(c => c.method), ['GET', 'GET', 'GET']);

  const pinned = transport([[200, bridge], [200, bridgeStatus], [200, bridge]]);
  await assert.rejects(deploy({ ...options, verifyGeneration: String(bridge.generation) }, manifest, pinned), /image/);
  assert.deepEqual(pinned.calls.map(call => call.method), ['GET', 'GET', 'GET']);

  const retry = transport([[200, bridge], [200, bridgeStatus], [200, bridge], [200, keyed], [200, status], [200, keyed]]);
  await deploy(options, manifest, retry);
  assert.deepEqual(retry.calls.map(c => c.method), ['GET', 'GET', 'GET', 'PUT', 'GET', 'GET']);
});

test('prevents downgrading an unknown deployed image and updates a keyed image directly', async () => {
  const previous = structuredClone(applied);
  const digest = 'sha256:' + 'c'.repeat(64);
  previous.generation--;
  previous.spec.services['demo-api'].image = 'ghcr.io/org/demo-api@' + digest;
  previous.spec.services['demo-api'].image_digest = digest;
  const unknown = transport([[200, previous]]);
  await assert.rejects(deploy(options, manifest, { ...unknown,
    replayFormat: (image) => image.endsWith(digest) ? undefined : 'keyed-v2',
  }), /prevents automatic migration/);
  assert.deepEqual(unknown.calls.map(c => c.method), ['GET']);
  const keyed = transport([[200, previous], [200, applied], [200, status], [200, applied]]);
  await deploy(options, manifest, keyed);
  assert.deepEqual(keyed.calls.map(c => c.method), ['GET', 'PUT', 'GET', 'GET']);
});

test('reads the replay format label from the specified immutable registry image', () => {
  const image = manifest.services['demo-api'].image;
  const run = (command, args, options) => {
    assert.equal(command, 'skopeo');
    assert.deepEqual(args, ['inspect', '--config', 'docker://' + image]);
    assert.equal(options.encoding, 'utf8');
    return JSON.stringify({ config: { Labels: { 'org.lean4human.replay-format': 'bridge-v2' } } });
  };
  assert.equal(imageReplayFormat(image, run), 'bridge-v2');
  assert.equal(imageReplayFormat(image, () => '{}'), undefined);
  assert.throws(() => imageReplayFormat(image, () => { throw Error('registry unavailable'); }), /registry unavailable/);
});
