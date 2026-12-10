import assert from 'node:assert/strict'
import test from 'node:test'
import { ALL_MILESTONE_KINDS, authNotice, cliServicePrompt, githubNotice, readAccountHonors, readContributions, requestGitHubAccount, requestDisclosure, requestSession, signInHref, updateBrowserAccount, type AccountHonors } from './account.ts'

import en from './messages/en/account.json' with { type: 'json' }
import zh from './messages/zh/account.json' with { type: 'json' }

const signedIn = { enabled: true, user: { subject: 'person-1', name: 'Ada' } }
const signedOut = { enabled: true, user: null }

test('activity login carries the fixed return destination and the current language', () => {
  for (const locale of ['zh', 'en']) {
    const url = new URL(signInHref(locale, 'agent-activity'), 'https://example.test')
    assert.equal(url.pathname, '/api/auth/nyxid/login')
    assert.deepEqual([...url.searchParams], [['lang', locale], ['returnTo', 'agent-activity']])
    assert.equal(signInHref(locale), '/api/auth/nyxid/login?lang=' + locale)
  }
})

test('a failed session read retains only the display identity until the next confirmed response', async () => {
  let state = updateBrowserAccount({ session: null }, signedIn)
  const unavailable = async () => new Response(null, { status: 503 })
  await assert.rejects(requestSession('session', undefined, unavailable), /503/)
  state = updateBrowserAccount(state, 'unavailable')
  assert.equal(state.session, null)
  assert.equal(state.displayIdentity, 'Ada')
  assert.equal(updateBrowserAccount(state, 'unavailable').displayIdentity, 'Ada')
  assert.deepEqual(updateBrowserAccount(state, signedIn).session, signedIn)

  const switched = updateBrowserAccount(state, 'changed')
  assert.equal(switched.session, null)
  assert.equal(switched.displayIdentity, undefined)
  assert.equal(updateBrowserAccount(switched, 'unavailable').displayIdentity, undefined)
  const bob = { enabled: true, user: { subject: 'person-2', name: null } }
  const next = updateBrowserAccount(switched, bob)
  assert.equal(next.displayIdentity, 'person-2')
  assert.deepEqual(next.session, bob)

  const guest = updateBrowserAccount(next, signedOut)
  assert.deepEqual(guest.session, signedOut)
  assert.equal(guest.displayIdentity, undefined)
})

test('the session endpoint supplies the account when sign-in is enabled', async () => {
  for (const state of [signedIn, { ...signedIn, hostedNyxID: true }, { ...signedIn, user: { subject: 'person-1', name: null } }, signedOut, { enabled: false, user: null }]) {
    const result = await requestSession('session', undefined, async (url, init) => {
      assert.equal(url, '/api/auth/nyxid/session')
      assert.equal(init?.method, 'GET')
      assert.equal(init?.credentials, 'same-origin')
      assert.equal(init?.cache, 'no-store')
      return Response.json(state)
    })
    assert.deepEqual(result, state)
  }
})

test('logout posts to the same-origin API and checks that the session ended', async () => {
  const result = await requestSession('logout', undefined, async (url, init) => {
    assert.equal(url, '/api/auth/nyxid/logout')
    assert.equal(init?.method, 'POST')
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(init?.body, undefined)
    return Response.json(signedOut)
  })
  assert.deepEqual(result, signedOut)
  await assert.rejects(requestSession('logout', undefined, async () => Response.json(signedIn)))
})

test('unavailable or malformed responses never appear as signed out', async () => {
  for (const payload of [null, {}, { enabled: false, user: signedIn.user }, { enabled: true, user: {} }]) {
    await assert.rejects(requestSession('session', undefined, async () => Response.json(payload)))
  }
  await assert.rejects(requestSession('session', undefined, async () => new Response(null, { status: 503 })), /503/)
})

test('only fixed provider outcomes reach the browser message', () => {
  for (const code of ['cancelled', 'unavailable', 'failed', 'serviceSignIn', 'serviceUnavailable']) assert.equal(authNotice(code), code)
  for (const marker of [null, 'anything from a query', 'constructor']) assert.equal(authNotice(marker), '')
})

test('assistant account calls bind the request to the verified subject', async () => {
  for (const action of ['session', 'logout'] as const) {
    await requestSession(action, undefined, async (_, init) => {
      assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
      return Response.json(signedOut)
    }, 'Ada/甲')
  }
})

test('GitHub linking and unlinking use the current subject and same-origin API', async () => {
  const urls = { status: '/api/auth/github/identity', start: '/api/auth/github/start?lang=zh', unlink: '/api/auth/github/identity' }
  const methods = { status: 'GET', start: 'POST', unlink: 'DELETE' }
  const status = { enabled: true, identity: { githubId: '9007199254740993', login: 'ada' } }
  const authorizeUrl = 'https://github.com/login/oauth/authorize?state=fixture'
  const requestFor = (action: keyof typeof urls): typeof fetch => async (url, init) => {
    assert.equal(url, urls[action])
    assert.equal(init?.method, methods[action])
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(init?.cache, 'no-store')
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
    if (action === 'status') return Response.json(status)
    if (action === 'start') return Response.json({ authorizeUrl })
    return new Response(null, { status: 204 })
  }
  assert.deepEqual(await requestGitHubAccount('status', 'Ada/甲', { request: requestFor('status') }), status)
  assert.equal(await requestGitHubAccount('start', 'Ada/甲', { locale: 'zh', request: requestFor('start') }), authorizeUrl)
  assert.equal(await requestGitHubAccount('unlink', 'Ada/甲', { request: requestFor('unlink') }), undefined)
})

test('the GitHub account client accepts only confirmed status and GitHub authorization redirects', async () => {
  assert.equal(githubNotice('conflict'), 'githubConflict')
  assert.equal(githubNotice('arbitrary message'), '')
  await assert.rejects(requestGitHubAccount('status', 'ada', {
    request: async () => Response.json({ enabled: true, identity: { githubId: 123, login: 'ada' } }),
  }))
  await assert.rejects(requestGitHubAccount('unlink', 'ada', {
    request: async () => Response.json({}),
  }))
  await assert.rejects(requestGitHubAccount('start', 'ada', {
    request: async () => Response.json({ authorizeUrl: 'https://outside.example/login/oauth/authorize' }),
  }))
})

const githubId = '9007199254740993'
const sha = 'd'.repeat(40)
const proof = {
  problemId: 'L4H-20261202-120102-ABCD-ExactCase', problemTitle: 'A proof problem', repositoryId: '9007199254740995',
  pullRequestNumber: '42', proofSha: sha,
  pullRequestUrl: 'https://github.com/example/problem/pull/42',
  commitUrl: 'https://github.com/example/problem/commit/' + sha,
  runUrl: 'https://github.com/example/problem/actions/runs/98/attempts/2',
}

test('contribution pages use the signed-in browser session and the returned cursor', async () => {
  const signal = new AbortController().signal
  const data = { githubId, contributions: [proof], nextCursor: '9007199254740995:42' }
  assert.deepEqual(await readContributions('Ada/甲', githubId, {
    locale: 'zh', cursor: '800:9', signal, request: async (url, init) => {
      assert.equal(url, '/api/v1/account/contributions?locale=zh&cursor=800%3A9')
      assert.equal(init?.credentials, 'same-origin')
      assert.equal(init?.cache, 'no-store')
      assert.equal(init?.signal, signal)
      const headers = new Headers(init?.headers)
      assert.equal(headers.get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
      assert.equal(headers.get('Authorization'), null)
      return Response.json(data)
    },
  }), data)
})

test('a stale binding or malformed positive proof cannot reach the account UI', async () => {
  const read = (data: unknown) => readContributions('ada', githubId, { locale: 'en', request: async () => Response.json(data) })
  for (const identity of [null, '777']) {
    await assert.rejects(read({ githubId: identity, contributions: [], nextCursor: null }), /github_binding_changed/)
  }
  for (const contribution of [
    { ...proof, commitUrl: 'https://example.test/commit/' + sha },
    { ...proof, commitUrl: 'https://github.com/example/problem/commit/' + 'a'.repeat(40) },
    { ...proof, pullRequestUrl: 'https://github.com/example/other/pull/42' },
    { ...proof, firstAccepted: 'true' },
    { ...proof, problemId: '../../other' },
    { ...proof, problemId: 'l4h-20261202-120102-ABCD-ExactCase' },
    { ...proof, problemId: '1' },
    { ...proof, problemId: 'L4H-000001' },
    { ...proof, problemId: undefined, problemNumber: '82' },
  ]) {
    await assert.rejects(read({ githubId, contributions: [contribution], nextCursor: null }), /Unexpected contribution/)
  }
  await assert.rejects(readContributions('ada', githubId, {
    locale: 'en', request: async () => Response.json({ error: 'sign_in_required' }, { status: 401 }),
  }), /401/)
})

test('proof contributions preserve optional verdicts and honors categories', async () => {
  const read = (contributions: unknown[]) => readContributions('ada', githubId, {
    locale: 'en', request: async () => Response.json({ githubId, contributions, nextCursor: null }),
  })
  const contributions = [
    proof,
    { ...proof, firstAccepted: true, verdict: 'proved', category: 'formalization' },
    { ...proof, firstAccepted: false, verdict: 'disproved', category: 'uncategorized' },
  ]
  assert.deepEqual((await read(contributions)).contributions, contributions)
  for (const fields of [{ verdict: 'unproved' }, { verdict: null }, { category: 'open_resolution' }, { category: null }]) {
    await assert.rejects(read([{ ...proof, ...fields }]), /Unexpected contribution/)
  }
})

const verifiedAt = '2026-12-09T05:00:00Z'
const unlinkedHonors: AccountHonors = {
  proofs: {
    linked: false, verifiedPullRequests: 0, acceptedSolutions: 0, formalizations: 0,
    openResolutions: 0, uncategorized: 0, proved: 0, disproved: 0,
  },
  papers: {
    submittedRounds: 0, acceptedRounds: 0, creditedCorrections: 0, independentReviews: 0,
    confirmedObjections: 0, activeAssignments: 0, credits: 0, pendingLimit: 5,
    restriction: { status: 'normal' }, activeCases: 0, openAppeals: 0,
  },
  milestones: [],
}
const linkedHonors: AccountHonors = {
  proofs: {
    ...unlinkedHonors.proofs, linked: true, githubId, verifiedPullRequests: 2, acceptedSolutions: 1, openResolutions: 1, disproved: 1,
    latestEvidence: {
      repositoryId: proof.repositoryId, problemId: proof.problemId, pullRequestNumber: '42', proofSha: sha,
      verdict: 'disproved', verifiedAt,
    },
  },
  papers: {
    ...unlinkedHonors.papers, submittedRounds: 1, acceptedRounds: 1, creditedCorrections: 1, independentReviews: 1,
    confirmedObjections: 1, activeAssignments: 1, nextAssignmentExpiresAt: '2026-12-10T05:00:00Z',
    credits: -1, pendingLimit: 1, restriction: { status: 'downgraded', reason: 'Duplicate submission', until: '2026-12-11T05:00:00Z' },
    activeCases: 1, openAppeals: 1,
  },
  milestones: [
    { kind: 'first_verified_proof', visibility: 'public_named', at: verifiedAt },
    { kind: 'first_accepted_solution', visibility: 'public_named', at: verifiedAt },
    { kind: 'first_open_resolution', visibility: 'public_named', at: verifiedAt },
    { kind: 'first_accepted_paper', visibility: 'public_pseudonymous', at: null },
    { kind: 'first_credited_correction', visibility: 'public_pseudonymous', at: null },
    { kind: 'first_independent_review', visibility: 'private_only', at: verifiedAt },
    { kind: 'first_confirmed_objection', visibility: 'private_only', at: null },
  ],
}

test('private account honors use the expected subject and read linked, restricted and unlinked accounts', async t => {
  const signal = new AbortController().signal
  const linkedWithoutId = { ...linkedHonors, proofs: { ...linkedHonors.proofs, githubId: undefined } }
  const responses = [linkedHonors, unlinkedHonors, linkedWithoutId]
  const fetch = t.mock.method(globalThis, 'fetch', async (_input: RequestInfo | URL, _init?: RequestInit) => {
    return Response.json(responses.shift())
  })
  assert.deepEqual(await readAccountHonors(signal, 'Ada/甲'), { status: 'ok', honors: linkedHonors })
  assert.deepEqual(await readAccountHonors(), { status: 'ok', honors: unlinkedHonors })
  const olderLinked = await readAccountHonors()
  assert.equal(olderLinked.status, 'ok')
  assert.equal(olderLinked.honors.proofs.githubId, undefined)
  const [url, init] = fetch.mock.calls[0].arguments
  assert.equal(url, '/api/v1/account/honors')
  assert.equal(init?.credentials, 'same-origin')
  assert.equal(init?.cache, 'no-store')
  assert.equal(init?.signal, signal)
  assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
  assert.equal(new Headers(fetch.mock.calls[1].arguments[1]?.headers).has('X-Chrono-Expected-Subject'), false)
  assert.deepEqual(ALL_MILESTONE_KINDS.map(({ kind, visibility }) => [kind, visibility]), [
    ['first_verified_proof', 'public_named'],
    ['first_accepted_solution', 'public_named'],
    ['first_open_resolution', 'public_named'],
    ['first_formalization', 'public_named'],
    ['first_accepted_paper', 'public_pseudonymous'],
    ['first_credited_correction', 'public_pseudonymous'],
    ['first_independent_review', 'private_only'],
    ['first_confirmed_objection', 'private_only'],
  ])
})

test('account honors distinguish an expired session and rebind from unavailable data', async t => {
  const invalid = [
    { ...linkedHonors, proofs: { ...linkedHonors.proofs, linked: 'true' } },
    { ...unlinkedHonors, proofs: { ...unlinkedHonors.proofs, githubId } },
    { ...linkedHonors, proofs: { ...linkedHonors.proofs, githubId: '0' } },
    { ...linkedHonors, proofs: { ...linkedHonors.proofs, latestEvidence: { ...linkedHonors.proofs.latestEvidence, proofSha: 'bad' } } },
    { ...linkedHonors, papers: { ...linkedHonors.papers, restriction: { status: 'downgraded', until: 10 } } },
    { ...linkedHonors, milestones: [{ kind: 'first_independent_review', visibility: 'public_named', at: null }] },
    { ...linkedHonors, milestones: [{ kind: 'first_verified_proof', visibility: 'public_named' }] },
  ]
  const responses = [
    new Response(null, { status: 401 }), new Response(null, { status: 409 }), new Response(null, { status: 503 }),
    new Response('{'), ...invalid.map(value => Response.json(value)),
  ]
  t.mock.method(globalThis, 'fetch', async () => {
    const response = responses.shift()
    if (!response) throw new TypeError('offline')
    return response
  })
  assert.deepEqual(await readAccountHonors(), { status: 'signed_out' })
  assert.deepEqual(await readAccountHonors(), { status: 'changed' })
  for (const status of ['HTTP 503', 'malformed JSON', ...invalid, 'network error']) {
    assert.deepEqual(await readAccountHonors(), { status: 'error' }, JSON.stringify(status))
  }
})

test('CLI prompts use the current deployment and choose its supported connection flow in both languages', () => {
  for (const copy of [en, zh]) {
    const origin = 'https://tenant.example'
    const catalog = cliServicePrompt(copy, origin, { id: 'catalog-42', catalogSlug: 'tenant-forum' })
    const shared = cliServicePrompt(copy, origin, { id: 'shared-7' })
    assert.ok(catalog && shared)
    for (const prompt of [catalog, shared]) {
      assert.deepEqual(prompt.match(/https?:\/\/[^\s]+/g)?.[0], origin)
      assert.ok(prompt.includes('command -v nyxid'))
      assert.ok(prompt.includes('nyxid service list --output json'))
      assert.ok(prompt.includes('api/v1/me'))
      assert.doesNotMatch(prompt, /\{(?:origin|id|slug)\}/)
    }
    assert.ok(catalog.includes('catalog-42'))
    assert.ok(catalog.includes('nyxid connect tenant-forum'))
    assert.ok(shared.includes('shared-7'))
    assert.ok(!shared.includes('nyxid connect'))
  }
})


test('a public HTTPS deployment can be added personally with or without an existing shared identity', () => {
  const origin = 'https://public.example:8443'
  const add = 'nyxid service add --custom --terminal --slug "$PUBLIC_SLUG" --label "https://public.example:8443 (public)" --auth-method none --endpoint-url "https://public.example:8443" --openapi-spec-url "https://public.example:8443/api/nyxid/openapi.json" --output json'
  for (const copy of [en, zh]) {
    assert.equal(cliServicePrompt(copy, 'http://localhost:5173'), null)
    for (const service of [undefined, { id: 'shared-7' }]) {
      const prompt = cliServicePrompt(copy, origin, service)
      assert.ok(prompt)
      assert.deepEqual(prompt.split('\n').filter(line => line.startsWith('nyxid service add ')), [add])
      assert.ok(prompt.includes('nyxid proxy request <slug> api/app --via-service <connection-id>'))
      assert.ok(prompt.includes('nyxid mcp discover --output json'))
      assert.equal(prompt.includes('api/v1/me'), Boolean(service))
    }
    const catalog = cliServicePrompt(copy, origin, { id: 'catalog-id', catalogSlug: 'example' })
    assert.ok(catalog)
    assert.deepEqual(catalog.split('\n').filter(line => line.startsWith('nyxid service add ')), [])
  }
})

test('hosted personal paper access verifies the signed account and its own connection', () => {
  for (const copy of [en, zh]) {
    const origin = 'https://public.example'
    const active = cliServicePrompt(copy, origin, { id: 'shared-7' }, true)
    assert.ok(active?.includes('--delegation-token-scope account:read'))
    assert.ok(active.includes('--identity-jwt-audience ' + origin))
    assert.ok(active.includes('nyxid proxy request <slug> api/v1/me --via-service <connection-id>'))
    assert.ok(!cliServicePrompt(copy, origin, { id: 'shared-7' })?.includes('account:read'))
  }
})

test('agent disclosure creation, private readback and correction bind the expected account and receipt', async () => {
  const id = 'ea29ede8-9f1e-4874-aeef-42f4db52745f'
  const subject = 'member/one'
  const agents = [{ tool: 'Codex', model: 'unknown', role: 'translated the lemma' }]
  const input = { area: 'proof', reference: 'PR 23', agents }
  for (const expected of [0, undefined, 1]) {
    const body = expected === undefined ? undefined : { ...input, expectedRevision: expected }
    const revision = (expected ?? 0) + 1
    const recorded = { ...input, id, revision }
    const result = await requestDisclosure(id, subject, body, undefined, async (url, options) => {
      assert.equal(url, '/api/v1/account/agent-disclosures/' + id)
      assert.equal(options?.method, body ? 'PUT' : 'GET')
      assert.equal(options?.credentials, 'same-origin')
      assert.equal(options?.cache, 'no-store')
      assert.equal(new Headers(options?.headers).get('X-Chrono-Expected-Subject'), 'member%2Fone')
      assert.equal(options?.body, body && JSON.stringify(body))
      return Response.json(recorded)
    })
    assert.deepEqual(result, recorded)
  }
  const stale = async () => Response.json({ error: 'agent_disclosure_changed' }, { status: 409 })
  await assert.rejects(requestDisclosure(id, subject, { ...input, expectedRevision: 1 }, undefined, stale), /agent_disclosure_changed/)
  const anotherReceipt = async () => Response.json({ ...input, id: '16273b09-d95c-4258-9093-9f178d5596c2', revision: 1 })
  await assert.rejects(requestDisclosure(id, subject, undefined, undefined, anotherReceipt), /unexpected_receipt/)
})
