import assert from 'node:assert/strict'
import test from 'node:test'
import { watchLeaderboard, type LeaderboardState } from './leaderboard.ts'

const start = Date.parse('2026-12-07T08:09:58.000Z')
const first = {
  updatedAt: '2026-12-07T08:00:03Z',
  entries: [{ githubId: '9007199254740993', login: 'nova', acceptedSolutions: 3 }],
}
const second = { updatedAt: '2026-12-07T08:20:01Z', entries: [] }
const classified = {
  ...first,
  entries: [{ ...first.entries[0], formalizations: 3, openResolutions: 0 }],
}

function observation() {
  let next = Promise.withResolvers<LeaderboardState>()
  return {
    take: () => next.promise,
    publish: (state: LeaderboardState) => {
      if (state.status === 'loading') return
      next.resolve(state)
      next = Promise.withResolvers<LeaderboardState>()
    },
  }
}

test('keeps legacy totals and accepts fully or partially classified first solutions', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const initial = events.take()
  const partial = { ...first, entries: [{ ...first.entries[0], formalizations: 1, openResolutions: 1 }] }
  const responses = [first, classified, partial].map(snapshot => Response.json(snapshot))
  const board = watchLeaderboard(events.publish, async () => responses.shift()!)
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: first, status: 'ready' })
  const updated = events.take()
  await board.refresh()
  assert.deepEqual(await updated, { snapshot: classified, status: 'ready' })
  const historical = events.take()
  await board.refresh()
  assert.deepEqual(await historical, { snapshot: partial, status: 'ready' })
})

test('an invalid breakdown cannot replace a valid snapshot', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const initial = events.take()
  const invalid = [
    { formalizations: 3 },
    { openResolutions: 3 },
    { formalizations: 2, openResolutions: -1 },
    { formalizations: 2, openResolutions: 2 },
    { formalizations: 1.5, openResolutions: 1.5 },
    { formalizations: 2, openResolutions: '1' },
    { formalizations: null, openResolutions: null },
  ]
  const responses = [classified, ...invalid.map(counts => ({
    ...first, entries: [{ ...first.entries[0], ...counts }],
  }))]
  const board = watchLeaderboard(events.publish, async () => Response.json(responses.shift()))
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: classified, status: 'ready' })
  for (const counts of invalid) {
    const updated = events.take()
    await board.refresh()
    assert.deepEqual(await updated, { snapshot: classified, status: 'error' }, JSON.stringify(counts))
  }
})

test('reads anonymously on open and each UTC ten-minute boundary, preserving the snapshot after failure', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const responses = [Response.json(first), new Response(null, { status: 500 }), Response.json(second)]
  let reads = 0
  const events = observation()
  const initial = events.take()
  const board = watchLeaderboard(events.publish, async (url, init) => {
    assert.equal(url, '/api/v1/leaderboard')
    assert.equal(init?.credentials, 'omit')
    assert.equal(init?.cache, 'no-store')
    return responses[reads++]
  })
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: first, status: 'ready' })
  t.mock.timers.tick(1_999)
  assert.equal(reads, 1)
  const failed = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await failed, { snapshot: first, status: 'error' })
  t.mock.timers.tick(599_999)
  assert.equal(reads, 2)
  const recovered = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await recovered, { snapshot: second, status: 'ready' })
})

test('an invalid initial snapshot offers a retry without recording a successful update', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const initial = events.take()
  const responses = [Response.json({ ...first, updatedAt: null }), Response.json(first)]
  const board = watchLeaderboard(events.publish, async () => responses.shift()!)
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: null, status: 'error' })
  const retried = events.take()
  board.refresh()
  assert.deepEqual(await retried, { snapshot: first, status: 'ready' })
})

test('superseded requests and responses arriving after unmount cannot publish or restart the timer', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const calls: { signal: AbortSignal; done: ReturnType<typeof Promise.withResolvers<Response>> }[] = []
  const states: LeaderboardState[] = []
  const events = observation()
  const board = watchLeaderboard(state => {
    states.push(state)
    events.publish(state)
  }, async (_, init) => {
    const done = Promise.withResolvers<Response>()
    calls.push({ signal: init!.signal!, done })
    return done.promise
  })
  t.mock.timers.tick(2_000)
  assert.equal(calls[0].signal.aborted, true)
  const ready = events.take()
  calls[1].done.resolve(Response.json(second))
  assert.deepEqual(await ready, { snapshot: second, status: 'ready' })
  calls[0].done.resolve(Response.json(first))
  t.mock.timers.tick(600_000)
  board.stop()
  assert.equal(calls[2].signal.aborted, true)
  calls[2].done.resolve(Response.json(first))
  await new Promise<void>(resolve => setImmediate(resolve))
  t.mock.timers.tick(1_200_000)
  assert.equal(calls.length, 3)
  assert.deepEqual(states.filter(state => state.status !== 'loading'), [{ snapshot: second, status: 'ready' }])
})

test('a snapshot from the previous server window gets one follow-up even when the browser clock is behind', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const responses = ['08:10:00', '08:10:15', '08:20:00'].map((time, i) =>
    Response.json(i === 2 ? second : first, { headers: { Date: 'Mon, 07 Dec 2026 ' + time + ' GMT' } }))
  const read = t.mock.fn(async () => responses.shift()!)
  const initial = events.take()
  const board = watchLeaderboard(events.publish, read)
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: first, status: 'delayed' })
  const followup = events.take()
  t.mock.timers.tick(15_000)
  assert.deepEqual(await followup, { snapshot: first, status: 'delayed' })
  t.mock.timers.tick(584_999)
  assert.equal(read.mock.callCount(), 2)
  const recovered = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await recovered, { snapshot: second, status: 'ready' })
})

test('a cold server at the ten-minute boundary can publish its first snapshot before the next window', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: Date.parse('2026-12-07T08:20:00Z') })
  const events = observation()
  const responses = [new Response(null, { status: 503 }), Response.json(second)]
  const initial = events.take()
  const board = watchLeaderboard(events.publish, async () => responses.shift()!)
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: null, status: 'error' })
  const ready = events.take()
  t.mock.timers.tick(15_000)
  assert.deepEqual(await ready, { snapshot: second, status: 'ready' })
})
