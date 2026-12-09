import assert from 'node:assert/strict';
import { performance } from 'node:perf_hooks';
import test from 'node:test';
import { setImmediate } from 'node:timers/promises';
import sample from './fixtures/staging-run.json' with { type: 'json' };
import { findStagedRelease } from './promotion.mjs';

const repository = sample.run.head_repository.full_name;
const expired = Array.from({ length: 100 }, (_, i) => ({
  ...sample.artifact, id: i + 1, expired: true,
}));

test('concurrent paginated lookups return each candidate within the local selection budget', async t => {
  const samples = 256;
  const concurrency = 8;
  const budgetMs = 50;
  const elapsed = [];
  async function select(index) {
    const sha = index.toString(16).padStart(40, '0');
    const run = { ...sample.run, id: 200 + index, head_sha: sha };
    const artifact = { ...sample.artifact, id: 400 + index,
      workflow_run: { ...sample.artifact.workflow_run, id: run.id, head_sha: sha } };
    const pages = [];
    const reads = [];
    const source = {
      async listArtifacts(page) {
        pages.push(page);
        assert.ok(page === 1 || page === 2, 'read beyond the available history');
        await setImmediate();
        return page === 1 ? expired : [artifact];
      },
      async getRun(id) {
        reads.push(id);
        await setImmediate();
        return run;
      },
      matchesCandidate: revision => revision === sha,
    };
    const start = performance.now();
    const result = await findStagedRelease(repository, source);
    elapsed.push(performance.now() - start);
    assert.deepEqual(result, { run, artifact });
    assert.deepEqual(pages, [1, 2]);
    assert.deepEqual(reads, [run.id]);
  }
  const start = performance.now();
  for (let offset = 0; offset < samples; offset += concurrency) {
    await Promise.all(Array.from({ length: concurrency }, (_, i) => select(offset + i)));
  }
  const windowMs = performance.now() - start;
  elapsed.sort((a, b) => a - b);
  const p95 = elapsed[Math.ceil(samples * 0.95) - 1];
  t.diagnostic(`mocked GitHub selection: ${samples} samples, concurrency ${concurrency}, 101 artifacts, 3 reads/sample, window ${windowMs.toFixed(2)} ms, p95 ${p95.toFixed(2)} ms, budget ${budgetMs} ms`);
  assert.ok(p95 <= budgetMs, `local selection p95 ${p95} ms exceeded ${budgetMs} ms`);
});

test('a failed second page withholds the candidate until the same input can be read', async () => {
  const outage = new Error('simulated GitHub second-page HTTP 503');
  const pages = [];
  const runs = [];
  let recovered = false;
  const source = {
    listArtifacts(page) {
      pages.push(page);
      if (page === 1) return expired;
      if (!recovered) throw outage;
      return [sample.artifact];
    },
    getRun(id) { runs.push(id); return sample.run; },
    matchesCandidate: sha => sha === sample.run.head_sha,
  };
  await assert.rejects(findStagedRelease(repository, source), outage);
  assert.deepEqual(pages, [1, 2]);
  assert.deepEqual(runs, []);
  recovered = true;
  assert.deepEqual(await findStagedRelease(repository, source), sample);
  assert.deepEqual(pages, [1, 2, 1, 2]);
  assert.deepEqual(runs, [sample.run.id]);
});
