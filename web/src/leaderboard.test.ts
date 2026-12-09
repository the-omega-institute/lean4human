import assert from 'node:assert/strict'
import test from 'node:test'
import { watchLeaderboard, type LeaderboardState } from './leaderboard.ts'

const start = Date.parse('2026-12-07T08:09:58.000Z')
const first = {
  updatedAt: '2026-12-07T08:00:03Z',
  formalizations: [{ githubId: '9007199254740993', login: 'nova', count: 3 }],
  openResolutions: [],
}
const second = { updatedAt: '2026-12-07T08:20:01Z', formalizations: [], openResolutions: [] }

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

test('keeps the independent order of both rankings and displays either category alone', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const nova = first.formalizations[0]
  const ash = { githubId: '17', login: 'ash', count: 1 }
  const openOnly = { ...first, formalizations: [], openResolutions: [ash] }
  const both = { ...first, formalizations: [nova, ash], openResolutions: [{ ...ash, count: 5 }, nova] }
  const responses = [first, openOnly, both].map(snapshot => Response.json(snapshot))
  const events = observation()
  const initial = events.take()
  const board = watchLeaderboard(events.publish, async () => responses.shift()!)
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: first, status: 'ready' })
  for (const snapshot of [openOnly, both]) {
    const updated = events.take()
    await board.refresh()
    assert.deepEqual(await updated, { snapshot, status: 'ready' })
  }
})

test('keeps only public representative evidence and still ranks rows with no usable representative', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const row = first.formalizations[0]
  const representative = { problemId: 'L4H-20261207-133000-2ABC-First-Solution', verdict: 'disproved' }
  const supplied = {
    ...first,
    formalizations: [{ ...row, representative: { ...representative, internalNote: 'discard' } }],
    openResolutions: [{ ...row, representative: { ...representative, problemId: '../private' } }],
  }
  const events = observation()
  const initial = events.take()
  const board = watchLeaderboard(events.publish, async () => Response.json(supplied))
  t.after(board.stop)
  assert.deepEqual(await initial, { status: 'ready', snapshot: {
    ...first, formalizations: [{ ...row, representative }], openResolutions: [row],
  } })
})

test('a missing category or invalid count in either ranking preserves the previous pair', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const entry = first.formalizations[0]
  const invalid = [
    { updatedAt: first.updatedAt, entries: [] },
    { ...first, openResolutions: null },
    { ...first, formalizations: [{}] },
    { ...first, openResolutions: [{ ...entry, count: 0 }] },
    { ...first, formalizations: [{ ...entry, count: 1.5 }] },
    { ...first, openResolutions: [{ ...entry, count: '1' }] },
  ]
  const responses = [first, ...invalid]
  const events = observation()
  const initial = events.take()
  const board = watchLeaderboard(events.publish, async () => Response.json(responses.shift()))
  t.after(board.stop)
  assert.deepEqual(await initial, { snapshot: first, status: 'ready' })
  for (const snapshot of invalid) {
    const updated = events.take()
    await board.refresh()
    assert.deepEqual(await updated, { snapshot: first, status: 'error' }, JSON.stringify(snapshot))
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

test('a valid push supersedes HTTP, an unavailable publication preserves data, and reconnect resumes from the current replica', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const sockets: WebSocket[] = []
  const requests: { done: ReturnType<typeof Promise.withResolvers<Response>>; signal: AbortSignal }[] = []
  const states: LeaderboardState[] = []
  const view = watchLeaderboard(state => states.push(state), async (_, init) => {
    const done = Promise.withResolvers<Response>()
    requests.push({ done, signal: init!.signal! })
    return done.promise
  }, path => {
    assert.equal(path, '/api/v1/leaderboard/live')
    const socket = { close() {} } as WebSocket
    sockets.push(socket)
    return socket
  })
  const push = (socket: WebSocket, data: unknown) => socket.onmessage!(new MessageEvent('message', { data: JSON.stringify(data) }))
  const flush = () => new Promise<void>(resolve => setImmediate(resolve))
  push(sockets[0], second)
  assert.equal(requests[0].signal.aborted, true)
  requests[0].done.resolve(Response.json(first))
  await flush()
  push(sockets[0], first)
  assert.deepEqual(states.at(-1), { snapshot: second, status: 'ready' })
  t.mock.timers.tick(1_200_000)
  assert.equal(requests.length, 1)
  push(sockets[0], { type: 'unavailable' })
  assert.deepEqual(states.at(-1), { snapshot: second, status: 'error' })
  sockets[0].onclose!(new Event('close') as CloseEvent)
  t.mock.timers.tick(1000)
  assert.equal(sockets.length, 2)
  assert.equal(requests.length, 1)
  t.mock.timers.tick(1000)
  assert.equal(requests.length, 2)
  requests[1].done.resolve(Response.json(first))
  await flush()
  assert.deepEqual(states.at(-1)?.snapshot, second)
  push(sockets[1], { ...second, updatedAt: '2026-12-07T08:30:00Z' })
  assert.equal(states.at(-1)?.snapshot?.updatedAt, '2026-12-07T08:30:00Z')
  view.stop()
  const before = states.length
  push(sockets[1], second)
  t.mock.timers.tick(1_200_000)
  assert.equal(states.length, before)
  assert.equal(requests.length, 2)
})
