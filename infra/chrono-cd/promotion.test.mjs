import assert from 'node:assert/strict';
import test from 'node:test';
import { findStagedRelease, releaseDestination, releaseInputsMatch, promotedManifest, requireHotfixIncluded, smokeStaging } from './promotion.mjs';
import { deploymentTarget, imageSpecs } from './release.mjs';
import sample from './fixtures/staging-run.json' with { type: 'json' };

const repository = 'org/example';
const sha = 'a'.repeat(40);
const tree = 'b'.repeat(40);
const { run, artifact } = sample;
const prod = { repository, app: 'sample', project: 'apps', org: 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa' };
const stage = { ...prod, org: 'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb' };
const digests = { web: 'sha256:' + 'c'.repeat(64), api: 'sha256:' + 'd'.repeat(64) };
const receipt = { run: '101', attempt: '2', repository, sha, tree, manifest: imageSpecs(deploymentTarget(stage), digests).create };
const source = { listArtifacts: () => [artifact], getRun: () => run, matchesCandidate: () => true };

test('routes pushes and manual revalidation of configured targets through their protected branches', () => {
  const base = { GITHUB_REF: 'refs/heads/dev', GITHUB_EVENT_NAME: 'push', CD_PROJECT: 'apps', CD_APP: 'l4h',
    STAGING_ORG: stage.org, PRODUCTION_ORG: prod.org };
  const main = { ...base, GITHUB_REF: 'refs/heads/main' };
  assert.equal(releaseDestination(base), 'staging');
  assert.equal(releaseDestination(main), 'production');
  assert.equal(releaseDestination({ ...base, GITHUB_EVENT_NAME: 'pull_request' }), 'checks');
  const manual = { GITHUB_REPOSITORY: repository, GITHUB_EVENT_NAME: 'workflow_dispatch', MANUAL_PROJECT: 'apps', MANUAL_APP: 'l4h' };
  assert.equal(releaseDestination({ ...base, ...manual, MANUAL_ORG: stage.org.toUpperCase() }), 'staging');
  assert.equal(releaseDestination({ ...main, ...manual, MANUAL_ORG: prod.org.toUpperCase() }), 'production');
  assert.equal(releaseDestination({ ...base, ...manual, MANUAL_APP: 'my-app' }), 'manual');
  assert.equal(releaseDestination({ ...base, ...manual, MANUAL_ORG: 'dddddddd-dddd-dddd-dddd-dddddddddddd' }), 'manual');
  for (const env of [{ ...base, STAGING_ORG: prod.org }, { ...base, STAGING_ORG: '' },
    { ...base, ...manual }, { ...main, ...manual, MANUAL_ORG: ' ' + prod.org },
    { ...base, ...manual, MANUAL_ORG: prod.org },
    { ...main, ...manual, MANUAL_ORG: stage.org }, { ...base, GITHUB_REF: 'refs/tags/dev' }]) {
    assert.throws(() => releaseDestination(env));
  }
});

test('hotfix is an explicit dispatch to the configured production target on main', () => {
  const env = { GITHUB_EVENT_NAME: 'workflow_dispatch', GITHUB_REF: 'refs/heads/main',
    GITHUB_REPOSITORY: repository, CD_PROJECT: 'apps', CD_APP: 'sample', PRODUCTION_ORG: prod.org,
    STAGING_ORG: stage.org, MANUAL_PROJECT: 'apps', MANUAL_APP: 'sample', MANUAL_ORG: prod.org, HOTFIX: 'true' };
  assert.equal(releaseDestination(env), 'hotfix');
  assert.equal(releaseDestination({ ...env, HOTFIX: 'false' }), 'production');
  for (const overrides of [{ GITHUB_EVENT_NAME: 'push' }, { GITHUB_EVENT_NAME: 'pull_request' },
    { GITHUB_REF: 'refs/heads/dev', MANUAL_ORG: stage.org }, { MANUAL_APP: 'another' },
    { GITHUB_REF: 'refs/tags/main' }, { PRODUCTION_ORG: '' }, { MANUAL_ORG: '' }]) {
    assert.throws(() => releaseDestination({ ...env, ...overrides }));
  }
});

test('hotfix accepts dev-only work when integrating the main changes would leave the dev tree intact', () => {
  const dev = 'c'.repeat(40);
  const base = 'd'.repeat(40);
  const failure = Object.assign(new Error('missing Git object'), { status: 128 });
  function check(mergedTree) {
    const calls = [];
    requireHotfixIncluded(sha, dev, (file, args) => {
      assert.equal(file, 'git');
      calls.push(args);
      if (args[0] === 'merge-base') return base;
      if (args[0] === 'rev-parse') return tree;
      if (mergedTree instanceof Error) throw mergedTree;
      return mergedTree;
    });
    assert.deepEqual(calls, [
      ['merge-base', sha + '^1', dev],
      ['rev-parse', dev + '^{tree}'],
      ['merge-tree', '--write-tree', '--merge-base=' + base, dev, sha],
    ]);
  }
  assert.throws(() => check(sha), /sync the main hotfix into dev/i);
  assert.throws(() => check(Object.assign(new Error('conflict'), { status: 1 })), /conflict/i);
  assert.throws(() => check(failure), error => error === failure);
  check(tree);
});

test('selects only an unexpired artifact in a completed dev push of the release workflow', async () => {
  assert.deepEqual(await findStagedRelease(repository, source), { artifact, run });
  const revalidated = { ...run, event: 'workflow_dispatch' };
  assert.deepEqual(await findStagedRelease(repository, { ...source, getRun: () => revalidated }), { artifact, run: revalidated });
  for (const overrides of [{ event: 'pull_request' }, { status: 'queued' }, { conclusion: 'failure' },
    { head_branch: 'main' }, { head_sha: tree }, { id: 99 }, { head_repository: { full_name: 'fork/example' } },
    { path: '.github/workflows/web.yml' }]) {
    await assert.rejects(findStagedRelease(repository, { ...source, getRun: () => ({ ...run, ...overrides }) }));
  }
  for (const overrides of [{ name: 'chrono-cd-2' }, { expired: true }, { workflow_run: { ...artifact.workflow_run, head_branch: 'main' } }]) {
    await assert.rejects(findStagedRelease(repository, { ...source, listArtifacts: () => [{ ...artifact, ...overrides }] }));
  }
  await assert.rejects(findStagedRelease(repository, { ...source, matchesCandidate: () => false }));
});

test('requires an equal tree or an ancestor with no registered release input changes', () => {
  const candidate = 'e'.repeat(40);
  const other = 'f'.repeat(40);
  const changes = (web, api, spec) => JSON.stringify({ web, api, spec });
  const invoke = (isAncestor, delta) => (file, args) => {
    if (file === 'git' && args[0] === 'rev-parse') return other;
    if (file === 'git' && args[0] === 'merge-base') {
      if (!isAncestor) throw Object.assign(new Error('no'), { status: 1 });
      return '';
    }
    assert.equal(file, 'bash');
    assert.deepEqual(args, ['.chrono-harness/ci/app-jobs.sh', sha, candidate]);
    return delta;
  };
  assert.equal(releaseInputsMatch(sha, candidate, tree, () => tree), true);
  assert.equal(releaseInputsMatch(sha, candidate, tree, invoke(true, changes(false, false, false))), true);
  assert.equal(releaseInputsMatch(sha, candidate, tree, invoke(false, changes(false, false, false))), false);
  for (const delta of [changes(true, false, false), changes(false, true, false), changes(false, false, true)]) {
    assert.equal(releaseInputsMatch(sha, candidate, tree, invoke(true, delta)), false);
  }
  assert.throws(() => releaseInputsMatch(sha, candidate, tree, invoke(true, '{}')));
});

test('rebuilds only the production spec from both staged digests and checks receipt identity', () => {
  const opts = { ...prod, stagingOrg: stage.org, sha, tree, run: '101', attempt: '2' };
  assert.deepEqual(promotedManifest(opts, receipt), imageSpecs(deploymentTarget(prod), digests).create);
  for (const bad of [{ sha: tree }, { tree: sha }, { run: '102' }, { attempt: '1' }, { repository: 'other/repo' },
    { manifest: imageSpecs(deploymentTarget(prod), digests).create }]) {
    assert.throws(() => promotedManifest(opts, { ...receipt, ...bad }));
  }
  const changed = structuredClone(receipt);
  changed.manifest.services['sample-web'].image = 'ghcr.io/other/repo-web@' + digests.web;
  assert.throws(() => promotedManifest(opts, changed));
});

test('staging smoke checks the page, published config and a Mongo-backed public read on the rollout origin', async () => {
  const config = { name: 'Sample', permissionNamespace: 'sample', layout: 'workspace', theme: 'nyx' };
  const routes = { '/': '<div id="root"></div>', '/api/app': JSON.stringify(config),
    '/api/v1/threads?space=public': '{"threads":[{}],"nextCursor":null}' };
  const visited = [];
  const request = (url, options) => {
    assert.equal(url.origin, 'https://stage.example');
    assert.equal(options.redirect, 'error');
    visited.push(url.pathname + url.search);
    return new Response(routes[url.pathname + url.search]);
  };
  await smokeStaging('https://stage.example', config, request);
  assert.deepEqual(visited, Object.keys(routes));
  for (const [path, body] of [['/', 'maintenance'], ['/api/app', '{}'], ['/api/v1/threads?space=public', '{}']]) {
    await assert.rejects(smokeStaging('https://stage.example', config, (url, options) =>
      url.pathname + url.search === path ? new Response(body) : request(url, options)));
  }
  await assert.rejects(smokeStaging('https://stage.example', config, () => new Response('', { status: 503 })));
});
