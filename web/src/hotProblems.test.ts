import assert from 'node:assert/strict'
import test from 'node:test'
import { CatalogError, readCatalogOverview, readVerifiedExample, type ProofInscription } from './problems.ts'
import { ProblemVoteError, readHotProblems, readProblemVote, voteForProblem, watchHotProblems } from './hotProblems.ts'

const problemId = 'L4H-20261202-120102-ABCD-TwoIsEven'
const row = { problemId, title: 'Two is even', tags: [{ category: 'subject', key: 'Arithmetic', en: 'Arithmetic', zh: '算术' }], voteCount: 3, voted: false }
const subject = 'Ada/甲'

test('the public feed works without a session cookie and preserves its ranking', async () => {
  const signal = new AbortController().signal
  const problems = [row, { ...row, problemId: 'L4H-20261202-120103-FEDC-ThreeIsOdd', voteCount: 2 }]
  assert.deepEqual(await readHotProblems('zh', null, signal, async (url, init) => {
    assert.equal(url, '/api/v1/problems/hot?locale=zh')
    assert.equal(init?.signal, signal)
    assert.equal(init?.credentials, 'omit')
    assert.equal(init?.cache, 'no-store')
    assert.equal(new Headers(init?.headers).has('X-Chrono-Expected-Subject'), false)
    return Response.json({ problems })
  }), { problems, requiresSignIn: false })
})

test('a signed-in feed is bound to the current account and exposes the recorded vote', async () => {
  const voted = { ...row, voted: true }
  assert.deepEqual(await readHotProblems('en', subject, new AbortController().signal, async (url, init) => {
    assert.equal(url, '/api/v1/problems/hot?locale=en')
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
    return Response.json({ problems: [voted] })
  }), { problems: [voted], requiresSignIn: false })
})

test('an expired or changed browser account can still read public votes', async () => {
  const signal = new AbortController().signal
  for (const status of [401, 409]) {
    const credentials: Array<RequestCredentials | undefined> = []
    const result = await readHotProblems('zh', subject, signal, async (url, init) => {
      assert.equal(url, '/api/v1/problems/hot?locale=zh')
      assert.equal(new Headers(init?.headers).get('x-chrono-hot-update'), '1')
      credentials.push(init?.credentials)
      if (init?.credentials === 'same-origin') return new Response(null, { status })
      return Response.json({ problems: [row] })
    }, true)
    assert.deepEqual(credentials, ['same-origin', 'omit'])
    assert.deepEqual(result, { problems: [row], requiresSignIn: true })
  }
})

test('the feed rejects invalid identifiers or inconsistent vote counts before rendering', async () => {
  const signal = new AbortController().signal
  for (const change of [{ problemId: '1' }, { voteCount: -1 }, { voteCount: 2.5 }, { voted: true, voteCount: 0 }]) {
    await assert.rejects(readHotProblems('zh', null, signal, async () => Response.json({ problems: [{ ...row, ...change }] })),
      /Unexpected hot problems response/)
  }
})

test('the detail reads one problem with either a public or account-bound request', async () => {
  const signal = new AbortController().signal
  for (const voter of [null, subject]) {
    const expected = { voteCount: 7, voted: voter !== null }
    const result = await readProblemVote(problemId, voter, signal, async (url, init) => {
      assert.equal(url, '/api/v1/problems/' + problemId + '/vote')
      assert.equal(init?.credentials, voter ? 'same-origin' : 'omit')
      assert.equal(init?.cache, 'no-store')
      assert.equal(init?.signal, signal)
      assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), voter && encodeURIComponent(voter))
      return Response.json(expected)
    })
    assert.deepEqual(result, expected)
  }
})

test('detail rejects inconsistent votes and preserves the reason a read failed', async () => {
  const signal = new AbortController().signal
  for (const data of [{ voted: true, voteCount: 0 }, { voted: false, voteCount: -1 }, { voteCount: 2 }, null]) {
    await assert.rejects(readProblemVote(problemId, null, signal, async () => Response.json(data)), /Unexpected vote/)
  }
  for (const [status, error] of [[401, 'login_required'], [409, 'problem_resolved'], [409, 'account_changed'], [404, 'missing']] as const) {
    await assert.rejects(readProblemVote(problemId, subject, signal, async () => Response.json({ error }, { status })),
      (cause: unknown) => cause instanceof ProblemVoteError && cause.status === status && cause.code === error)
  }
})

test('voting and retrying send the same authenticated PUT without an identity in the body', async () => {
  const signal = new AbortController().signal
  const request: typeof fetch = async (url, init) => {
    assert.equal(url, '/api/v1/problems/' + problemId + '/vote')
    assert.equal(init?.method, 'PUT')
    assert.equal(init?.signal, signal)
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(init?.body, undefined)
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
    return new Response(null, { status: 204 })
  }
  await voteForProblem(problemId, subject, signal, request)
  await voteForProblem(problemId, subject, signal, request)
})

test('a stale problem or changed account surfaces the API failure', async () => {
  const signal = new AbortController().signal
  for (const [status, error] of [[409, 'problem_resolved'], [409, 'account_changed'], [401, 'login_required']] as const) {
    await assert.rejects(voteForProblem(problemId, subject, signal, async () => Response.json({ error }, { status })),
      (cause: unknown) => cause instanceof ProblemVoteError && cause.code === error && cause.status === status)
  }
})
const proofSha = 'f'.repeat(40)
const inscription: ProofInscription = {
  verdict: 'proved', proofSha, commitUrl: `https://github.com/example/two-is-even/commit/${proofSha}`,
  runId: null, runAttempt: null, runUrl: null, pullRequestNumber: null, pullRequestUrl: null,
  author: { githubId: '42', login: 'ada' }, verifiedAt: '2026-12-07T00:15:30Z',
}

test('verified examples request the first localized result and preserve its inscription', async () => {
  const signal = new AbortController().signal
  for (const [locale, status] of [['zh', 'proved'], ['en', 'disproved']] as const) {
    const example = { ...row, status, inscription: { ...inscription, verdict: status } }
    const result = await readVerifiedExample(locale, status, signal, async (url, init) => {
      assert.equal(url, '/api/v1/problems?locale=' + locale + '&tag.status=' + status + '&limit=1')
      assert.equal(init?.signal, signal)
      return Response.json({ problems: [example] })
    })
    assert.deepEqual(result, example)
  }
})

test('an empty example is distinct from an unavailable or mismatched result', async () => {
  const signal = new AbortController().signal
  const read = (response: Response) => readVerifiedExample('en', 'proved', signal, async () => response)
  assert.equal(await read(Response.json({ problems: [] })), null)
  await assert.rejects(read(new Response(null, { status: 503 })), /503/)
  await assert.rejects(read(Response.json({ problems: [{ ...row, status: 'disproved' }] })), /example/)
  await assert.rejects(read(Response.json({ problems: [{ ...row, status: 'proved',
    inscription: { ...inscription, verdict: 'disproved' } }] })), /invalid verified example/)
})

const overview = { totalProblems: 10, unprovedProblems: 7, provedProblems: 2, disprovedProblems: 1, inscribedDiscoverers: 2 }

test('the public catalog overview returns the live counts', async () => {
  const signal = new AbortController().signal
  const result = await readCatalogOverview(signal, async (url, init) => {
    assert.equal(url, '/api/v1/problems/overview')
    assert.equal(init?.signal, signal)
    return Response.json(overview)
  })
  assert.deepEqual(result, overview)
})

test('the catalog overview rejects inconsistent totals and non-integer or negative counts', async () => {
  const signal = new AbortController().signal
  const read = (change: Partial<typeof overview>) =>
    readCatalogOverview(signal, async () => Response.json({ ...overview, ...change }))
  await assert.rejects(read({ totalProblems: 11 }), /Inconsistent catalog overview/)
  await assert.rejects(read({ unprovedProblems: -1, provedProblems: 10 }), /Invalid catalog overview/)
  await assert.rejects(read({ inscribedDiscoverers: 1.5 }), /Invalid catalog overview/)
})

test('the catalog overview reports an unsuccessful HTTP response as a CatalogError', async () => {
  const signal = new AbortController().signal
  await assert.rejects(readCatalogOverview(signal, async () => new Response(null, { status: 503 })),
    (cause: unknown) => cause instanceof CatalogError && cause.status === 503)
})

test('live invalidations batch authenticated reads and stopping discards a late response', async () => {
  const pending: ReturnType<typeof Promise.withResolvers<Response>>[] = []
  const feeds: boolean[] = []
  const socket = { close() {} } as WebSocket
  const view = watchHotProblems('zh', subject, feed => feeds.push(feed.problems[0].voted), assert.fail, async (url, init) => {
    assert.equal(url, '/api/v1/problems/hot?locale=zh')
    const headers = new Headers(init?.headers)
    assert.equal(headers.get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
    assert.equal(headers.get('x-chrono-hot-update'), pending.length === 0 ? null : '1')
    const response = Promise.withResolvers<Response>()
    pending.push(response)
    return response.promise
  }, path => {
    assert.equal(path, '/api/v1/problems/hot/live')
    return socket
  })
  const change = () => socket.onmessage!(new MessageEvent('message', { data: '{"type":"invalidate"}' }))
  change()
  change()
  // A vote finishing during an invalidation waits for the trailing authenticated read.
  let confirmed = false
  const confirmation = view.refresh()!.then(() => { confirmed = true })
  assert.equal(pending.length, 1)
  const flush = () => new Promise<void>(resolve => setImmediate(resolve))
  pending[0].resolve(Response.json({ problems: [row] }))
  await flush()
  assert.equal(pending.length, 2)
  assert.equal(confirmed, false)
  pending[1].resolve(Response.json({ problems: [{ ...row, voted: true }] }))
  await confirmation
  assert.equal(confirmed, true)
  assert.deepEqual(feeds, [false, true])
  change()
  view.stop()
  pending[2].resolve(Response.json({ problems: [row] }))
  await flush()
  assert.deepEqual(feeds, [false, true])
  assert.equal(pending.length, 3)
})
