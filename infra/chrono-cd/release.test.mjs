import assert from 'node:assert/strict';
import test from 'node:test';
import { deploymentTarget, imageSpecs } from './release.mjs';

const input = {
  repository: 'OctoCat/Blue-Print',
  project: 'apps',
  app: 'team-board',
  org: '',
};
const org = 'b71c08c8-ed8a-462e-9e05-4b417591a237';
const digests = { web: 'sha256:' + 'a'.repeat(64), api: 'sha256:' + 'b'.repeat(64) };

test('a derived repository gets two same-origin services pinned to its own build', () => {
  const target = deploymentTarget(input);
  const { create, update } = imageSpecs(target, digests);
  assert.equal(target.imagePrefix, 'ghcr.io/octocat/blue-print');
  assert.deepEqual(target.paths, {
    app: 'api/v1/projects/apps/apps/team-board',
    status: 'api/v1/projects/apps/apps/team-board/status',
  });
  for (const [kind, route, healthPath] of [['web', '/', '/healthz'], ['api', '/api', '/api/healthz']]) {
    const service = 'team-board-' + kind;
    const image = 'ghcr.io/octocat/blue-print-' + kind + '@' + digests[kind];
    const bindings = kind === 'api' ? { env: { MONGODB_MAX_POOL_SIZE: '8' }, addon_env: { mongodb: { uri: 'MONGODB_URI', database: 'MONGODB_DATABASE' } } } : {};
    const replicas = kind === 'web' ? 2 : 3;
    assert.deepEqual(create.services[service], {
      image, replicas, port: 8080, routes: [route], health_path: healthPath, ...bindings,
    });
    assert.deepEqual(update.services[service], kind === 'web' ? { image, replicas, autoscaling: null } : { image });
  }
  assert.deepEqual(create.addons, { mongodb: {} });
  assert.deepEqual(Object.keys(update), ['services']);
});

test('organization paths bind reads and writes to the selected owner', () => {
  const target = deploymentTarget({ ...input, org });
  assert.equal(target.paths.app, 'api/v1/projects/apps/apps/team-board?org_id=' + org);
  assert.equal(target.paths.status, 'api/v1/projects/apps/apps/team-board/status?org_id=' + org);
  const { create, update } = imageSpecs(target, digests);
  assert.equal(create.target_org_id, org);
  assert.deepEqual(update.services['team-board-api'].env, { NYXID_ORG_ID: org });
  assert.deepEqual(create.services['team-board-api'].env, { NYXID_ORG_ID: org, MONGODB_MAX_POOL_SIZE: '8' });
});

test('valid long app names and reserved service prefixes yield valid service names', () => {
  const names = ['x'.repeat(40), 'x'.repeat(39) + 'y', 'tenant-service'];
  const allServices = names.flatMap(app =>
    Object.keys(imageSpecs(deploymentTarget({ ...input, app }), digests).create.services));
  assert.equal(new Set(allServices).size, 6);
  for (const service of allServices) {
    assert.ok(service.length <= 40);
    assert.ok(!service.startsWith('tenant-'));
  }
});

test('GitHub repo names with consecutive separators get stable chrono-cd compatible package names', () => {
  for (const repo of ['my--app', 'my__app', '.github']) {
    const target = deploymentTarget({ ...input, repository: 'OctoCat/' + repo });
    assert.match(target.imagePrefix, /^ghcr\.io\/octocat\/app-[0-9a-f]{16}$/);
  }
});

test('rejects unsuitable targets and incomplete or mutable images', () => {
  for (const [field, value] of [['app', 'nyx'], ['app', 'a'.repeat(41)], ['app', 'a/b'],
    ['project', 'P'], ['org', 'id?org_id=x'], ['repository', '../example']]) {
    assert.throws(() => deploymentTarget({ ...input, [field]: value }));
  }
  const target = deploymentTarget(input);
  for (const invalid of [{ ...digests, web: 'latest' }, { api: digests.api }]) {
    assert.throws(() => imageSpecs(target, invalid), /web/);
  }
});
