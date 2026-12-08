import assert from 'node:assert/strict'
import test from 'node:test'
import { mathRenderSource, bareDisplayLine } from './mathSource.ts'
import {
  readCatalogOverview, watchCatalogOverview, type CatalogOverviewState,
} from './problems.ts'

test('paper quotes allow complete bare TeX expressions while preserving surrounding prose', () => {
  const formula = String.raw`\varphi(n)\psi(n)\geq n^{2}-1`
  const mixed = 'For every $n > 1$, we have $a+b > n$.'
  assert.equal(mathRenderSource(formula, true), '\\[' + formula + '\\]')
  assert.equal(mathRenderSource(formula, false), null)
  for (const bare of ['a\\leq b', 'x^{n-1}', '\\operatorname{rank}(A)\\geq 1']) {
    assert.equal(mathRenderSource(bare, true), '\\[' + bare + '\\]')
  }
  assert.equal(mathRenderSource(mixed, true), mixed)
  assert.equal(mathRenderSource(mixed, false), mixed)
  for (const plain of ['For every integer n ≥ 2.', '若 n ≥ 2，则成立。', '\\alpha is a parameter.']) {
    assert.equal(mathRenderSource(plain, true), null)
  }
})

test('source citations recognize explicitly displayed TeX lines and keep prose verbatim', () => {
  const line = String.raw`\displaystyle\varphi^{k}(n)\big(\psi(n)+\sigma(n)\big) \displaystyle\geq 2(n+1).`
  assert.equal(bareDisplayLine(line), true)
  assert.equal(bareDisplayLine('  ' + line), true)
  for (const ordinary of ['§2. Theorem 12, inequality (14).', 'See ' + line,
    String.raw`\displaystyle is a TeX command.`, String.raw`\[x^2\]`, '$20', 'x^2']) {
    assert.equal(bareDisplayLine(ordinary), false)
  }
})

const start = Date.parse('2026-12-07T08:09:58.000Z')
const legacy = {
  totalProblems: 3, unprovedProblems: 1, provedProblems: 2, disprovedProblems: 0, inscribedDiscoverers: 1,
}
const first = { ...legacy, updatedAt: '2026-12-07T08:00:03Z' }
const second = { ...legacy, updatedAt: '2026-12-07T08:20:01Z', inscribedDiscoverers: 2 }

function observation() {
  let next = Promise.withResolvers<CatalogOverviewState>()
  return {
    take: () => next.promise,
    publish: (state: CatalogOverviewState) => {
      if (state.status === 'loading') return
      next.resolve(state)
      next = Promise.withResolvers<CatalogOverviewState>()
    },
  }
}

test('accepts legacy overview counts and preserves the timestamp on new snapshots', async () => {
  const signal = new AbortController().signal
  for (const overview of [legacy, first]) {
    const result = await readCatalogOverview(signal, async (url, init) => {
      assert.equal(url, '/api/v1/problems/overview')
      assert.equal(init?.signal, signal)
      return Response.json(overview)
    })
    assert.deepEqual(result, overview)
  }
  for (const updatedAt of [null, 1, '', 'invalid', {}]) {
    await assert.rejects(
      readCatalogOverview(signal, async () => Response.json({ ...legacy, updatedAt })),
      /Invalid catalog overview timestamp/,
    )
  }
  await assert.rejects(
    readCatalogOverview(signal, async () => Response.json({ ...first, totalProblems: 0 })),
    /Inconsistent catalog overview/,
  )
})

test('uses ten-minute UTC windows and reads legacy snapshots as ready during rollout', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const initial = events.take()
  const reads = t.mock.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    assert.equal(url, '/api/v1/problems/overview')
    assert.equal(init?.credentials, 'omit')
    assert.equal(init?.cache, 'no-store')
    return Response.json(legacy)
  })
  const watcher = watchCatalogOverview(events.publish, reads)
  t.after(watcher.stop)
  assert.deepEqual(await initial, { snapshot: legacy, status: 'ready' })
  t.mock.timers.tick(1_999)
  assert.equal(reads.mock.callCount(), 1)
  const boundary = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await boundary, { snapshot: legacy, status: 'ready' })
  t.mock.timers.tick(599_999)
  assert.equal(reads.mock.callCount(), 2)
  const next = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await next, { snapshot: legacy, status: 'ready' })
})

test('uses server Date for a single delayed follow-up and keeps timestamps monotonic', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const response = (data: unknown, time: string) =>
    Response.json(data, { headers: { Date: 'Mon, 07 Dec 2026 ' + time + ' GMT' } })
  const responses = [
    response(first, '08:10:00'), response(first, '08:10:15'),
    response(second, '08:20:01'), response(first, '08:20:02'), response(legacy, '08:20:03'),
  ]
  const read = t.mock.fn(async () => responses.shift()!)
  const initial = events.take()
  const watcher = watchCatalogOverview(events.publish, read)
  t.after(watcher.stop)
  assert.deepEqual(await initial, { snapshot: first, status: 'delayed' })
  t.mock.timers.tick(14_999)
  assert.equal(read.mock.callCount(), 1)
  const followup = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await followup, { snapshot: first, status: 'delayed' })
  t.mock.timers.tick(584_999)
  assert.equal(read.mock.callCount(), 2)
  const recovered = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await recovered, { snapshot: second, status: 'ready' })
  for (let i = 0; i < 2; i++) {
    const refreshed = events.take()
    await watcher.refresh()
    assert.deepEqual(await refreshed, { snapshot: second, status: 'ready' })
  }
})

test('retains the last good snapshot after HTTP, network, or validation errors', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const responses = [
    () => new Response(null, { status: 503 }),
    () => Response.json(first),
    () => new Response(null, { status: 503 }),
    () => new Response(null, { status: 500 }),
    () => { throw new Error('offline') },
    () => Response.json({ ...first, updatedAt: 'invalid' }),
  ]
  const initial = events.take()
  const watcher = watchCatalogOverview(events.publish, async () => responses.shift()!())
  t.after(watcher.stop)
  assert.deepEqual(await initial, { snapshot: null, status: 'error' })
  const ready = events.take()
  await watcher.refresh()
  assert.deepEqual(await ready, { snapshot: first, status: 'ready' })
  for (let i = 0; i < 4; i++) {
    const failed = events.take()
    await watcher.refresh()
    assert.deepEqual(await failed, { snapshot: first, status: 'error' })
  }
})

test('stop aborts the pending read and clears scheduled refreshes', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const pending = Promise.withResolvers<Response>()
  const states: CatalogOverviewState[] = []
  let signal: AbortSignal | null | undefined
  const read = t.mock.fn(async (_: RequestInfo | URL, init?: RequestInit) => {
    signal = init?.signal
    return pending.promise
  })
  const watcher = watchCatalogOverview(state => states.push(state), read)
  watcher.stop()
  assert.equal(signal?.aborted, true)
  pending.resolve(Response.json(first))
  await new Promise<void>(resolve => setImmediate(resolve))
  t.mock.timers.tick(1_200_000)
  await watcher.refresh()
  assert.equal(read.mock.callCount(), 1)
  assert.deepEqual(states, [{ snapshot: null, status: 'loading' }])
})
