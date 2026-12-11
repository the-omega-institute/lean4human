import assert from 'node:assert/strict';
import test from 'node:test';
import { findStagedRelease, releaseDestination, mainRelease, mergedMainPull, stagingMatches, releaseInputsMatch, promotedManifest, requireHotfixIncluded, smokeStaging } from './promotion.mjs';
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

const mainPull = { base: { ref: 'main', sha: 'f'.repeat(40), repo: { full_name: repository } },
  head: { ref: 'release/current', sha, repo: { full_name: repository } } };

test('only the frozen release branch or a same-repository hotfix qualifies for main', () => {
  assert.equal(mainRelease(repository, mainPull), 'batch');
  assert.equal(mainRelease(repository, { ...mainPull, head: { ...mainPull.head, ref: 'hotfix/selected-feature' } }), 'single');
  for (const overrides of [{ ref: 'dev' }, { ref: 'release/another' }, { ref: 'hotfix/' },
    { repo: { full_name: 'other/fork' } }, { sha: '' }]) {
    assert.throws(() => mainRelease(repository, { ...mainPull, head: { ...mainPull.head, ...overrides } }));
  }
  const merged = { ...mainPull, merged_at: '2026-12-12T00:00:00Z', merge_commit_sha: tree };
  assert.deepEqual(mergedMainPull(repository, tree, [mainPull, merged]), merged);
  for (const candidates of [[], [mainPull], [merged, merged], [{ ...merged, merge_commit_sha: sha }],
    [{ ...merged, base: { ...merged.base, ref: 'dev' } }]]) {
    assert.throws(() => mergedMainPull(repository, tree, candidates));
  }
});

test('batch receipts must match the frozen dev head and inputs of the main candidate', () => {
  assert.equal(stagingMatches('batch', mainPull, sha, tree, sha, () => tree), true);
  assert.equal(stagingMatches('batch', mainPull, sha, tree, tree, () => tree), false);
  const changed = (file, args) => {
    if (file === 'bash') return JSON.stringify({ web: true, api: false, spec: false });
    return args[0] === 'rev-parse' ? 'e'.repeat(40) : '';
  };
  assert.equal(stagingMatches('batch', mainPull, sha, tree, sha, changed), false);
});

test('single-release evidence must contain the candidate even when other dev work was staged', () => {
  const calls = [];
  const git = (file, args) => {
    assert.equal(file, 'git');
    calls.push(args);
    return args[0] === 'merge-base' ? mainPull.base.sha : tree;
  };
  assert.equal(stagingMatches('single', mainPull, sha, tree, run.head_sha, git), true);
  assert.deepEqual(calls[0], ['merge-base', mainPull.base.sha, run.head_sha]);
  for (const trial of ['d'.repeat(40), Object.assign(new Error('conflict'), { status: 1 })]) {
    assert.equal(stagingMatches('single', mainPull, sha, tree, run.head_sha, (file, args) => {
      if (args[0] !== 'merge-tree') return git(file, args);
      if (trial instanceof Error) throw trial;
      return trial;
    }), false);
  }
});

test('hotfix accepts dev-only work when integrating the main changes would leave the dev tree intact', () => {
  const dev = 'c'.repeat(40);
  const base = 'd'.repeat(40);
  const failure = Object.assign(new Error('missing Git object'), { status: 128 });
  function check(mergedTree) {
    const calls = [];
    requireHotfixIncluded(sha, dev, mainPull.base.sha, (file, args) => {
      assert.equal(file, 'git');
      calls.push(args);
      if (args[0] === 'merge-base') return base;
      if (args[0] === 'rev-parse') return tree;
      if (mergedTree instanceof Error) throw mergedTree;
      return mergedTree;
    });
    assert.deepEqual(calls, [
      ['merge-base', mainPull.base.sha, dev],
      ['rev-parse', dev + '^{tree}'],
      ['merge-tree', '--write-tree', '--merge-base=' + base, dev, sha],
    ]);
  }
  assert.throws(() => check(sha), /sync the main hotfix into dev/i);
  assert.throws(() => check(Object.assign(new Error('conflict'), { status: 1 })), /sync the main hotfix/i);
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
