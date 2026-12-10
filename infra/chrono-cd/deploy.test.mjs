import assert from 'node:assert/strict';
import test from 'node:test';
import { deploy } from './deploy.mjs';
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
applied.spec.services['demo-api'].env = { NYXID_REPLAY_BRIDGE: 'false' };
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
  return { calls, request: async (url, init) => {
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
  created.services['demo-api'].env = { NYXID_REPLAY_BRIDGE: 'false' };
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
  latest.spec.services['demo-api'].env = { NYXID_REPLAY_BRIDGE: 'false', CUSTOM: 'yes', NYXID_ORG_ID: org };
  const before = structuredClone(latest);
  before.generation = 2;
  before.spec.services['demo-api'].env = { NYXID_REPLAY_BRIDGE: 'false', CUSTOM: 'yes' };
  before.spec.services.worker = { image: 'ghcr.io/team/worker:v1', image_digest: digests.web };
  const io = transport([[200, before], [200, latest], [200, status], [200, latest]]);
  await deploy({ ...options, org }, orgManifest, io);
  const body = JSON.parse(io.calls[1].body);
  assert.equal(io.calls[1].headers['If-Match'], '2');
  assert.equal(body.services['demo-api'].image, manifest.services['demo-api'].image);
  assert.deepEqual(body.services['demo-api'].env, { NYXID_REPLAY_BRIDGE: 'false', CUSTOM: 'yes', NYXID_ORG_ID: org });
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
  const env = { NYXID_REPLAY_BRIDGE: 'false', CUSTOM: 'yes', L4H_PUBLISHER_ORG_ID: org };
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
    const io = transport([[200, applied], [200, incomplete]]);
    await assert.rejects(deploy(options, manifest, io));
    assert.equal(io.calls.length, 2);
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
    await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, incomplete]])), /replicas/);
  }

  api.pods[0].ready = false;
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, rolling]])), /replicas/);
  api.pods[0].ready = true;
  api.pods[3].ready = true;
  api.ready = 4;
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, rolling]])), /replicas/);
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
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, stale]])), /replicas/);

  const missingPod = structuredClone(status);
  missingPod.services['demo-api'].pods.pop();
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, missingPod]])), /replicas/);

  const lost = structuredClone(applied);
  lost.spec.services['demo-api'].replicas = 1;
  await assert.rejects(deploy(options, manifest, transport([[200, applied], [200, status], [200, lost]])), /replicas/);
});

test('migrates an existing app only after the old pods exit and their assertions expire', async () => {
  const old = structuredClone(applied);
  delete old.spec.services['demo-api'].env;
  old.spec.services['demo-api'].image = 'ghcr.io/org/demo-api:legacy';
  const bridge = structuredClone(applied);
  bridge.generation = old.generation + 1;
  bridge.spec.services['demo-api'].env.NYXID_REPLAY_BRIDGE = 'true';
  const keyed = { ...applied, generation: bridge.generation + 1 };
  const io = transport([[200, old], [200, bridge], [200, status], [200, bridge],
    [200, keyed], [200, status], [200, keyed]]);
  const waits = [];
  await deploy(options, manifest, { ...io, pause: async ms => waits.push(ms) });
  const writes = io.calls.filter(c => c.method === 'PUT');
  assert.deepEqual(writes.map(c => JSON.parse(c.body).services['demo-api'].env.NYXID_REPLAY_BRIDGE), ['true', 'false']);
  assert.deepEqual(writes.map(c => c.headers['If-Match']), [String(old.generation), String(bridge.generation)]);
  assert.deepEqual(waits, [60_000, 66_000, 60_000]);

  const retiring = structuredClone(status);
  retiring.services['demo-api'].replicas++;
  retiring.services['demo-api'].pods.push({ ready: false });
  const partial = transport([[200, bridge], [200, retiring]]);
  await assert.rejects(deploy(options, manifest, partial), /previous API pods/);
  assert.deepEqual(partial.calls.map(c => c.method), ['GET', 'GET']);

  const retry = transport([[200, bridge], [200, status], [200, bridge], [200, keyed], [200, status], [200, keyed]]);
  await deploy(options, manifest, retry);
  assert.deepEqual(retry.calls.map(c => c.method), ['GET', 'GET', 'GET', 'PUT', 'GET', 'GET']);
});
