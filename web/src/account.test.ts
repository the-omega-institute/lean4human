import { startBrowserPresence } from './browserPresence.ts'
import { assignmentOutcome, readAssignments, type Assignment } from './paperAssignmentModel.ts'
import assert from 'node:assert/strict'
import { dirname } from 'node:path'
import test, { type TestContext } from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'
import {
  ALL_MILESTONE_KINDS, authNotice, cliServicePrompt, githubNotice, honorEvidenceHref, orcidAccountView,
  paperEvidenceHref, readAccountHonors, readContributions, readDisclosure, readOrcidAccount, requestGitHubAccount,
  readPaperPreferences, savePaperPreferences, type PaperPreferences, readZenodoSubmissions,
  leaderboardEditor, requestLeaderboardParticipation, requestSession, signInHref, updateBrowserAccount, type AccountHonors,
  rememberResearchLogin, takeResearchLogin,
} from './account.ts'
import { pageHref } from './locale.ts'
import { paperHref } from './paperRoutes.ts'
import { problemHref } from './problems.ts'

import en from './messages/en/account.json' with { type: 'json' }
import zh from './messages/zh/account.json' with { type: 'json' }

const signedIn = { enabled: true, user: { subject: 'person-1', name: 'Ada' } }
const signedOut = { enabled: true, user: null }

const ticket: Assignment = {
  roundId: 'a'.repeat(24), title: 'A lemma', status: 'pending', issuedAt: null,
  expiresAt: '2026-12-12T12:00:00Z', claimed: true, timeoutPenalty: 1, missedAssignments: 2,
}
const observation = { subject: 'a/b', observedAt: '2026-12-12T11:00:00Z', tasks: [ticket], watch: null }
const watched = { roundId: ticket.roundId, reviewed: false, materialOnly: false, missedAssignments: 2 }

test('personal assignments are read-only, bound to the signed-in account and independent of history paging', async () => {
  const signal = new AbortController().signal
  const path = '/api/v1/account/paper-assignments'
  const invitation = { ...ticket, claimed: false, timeoutPenalty: 0 }
  const first = await readAssignments(observation.subject, undefined, signal, async (url, init) => {
    assert.equal(url, path)
    assert.equal(init?.method ?? 'GET', 'GET')
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(init?.cache, 'no-store')
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'a%2Fb')
    assert.equal(init?.signal, signal)
    return Response.json({ ...observation, tasks: [invitation] })
  })
  assert.deepEqual(first.tasks, [invitation])
  await readAssignments(observation.subject, ticket, signal, async url => {
    assert.equal(url, path + '?watch=' + ticket.roundId)
    return Response.json({ ...observation, watch: watched })
  })
  await assert.rejects(readAssignments('other', undefined, signal, async () => Response.json(observation)), /accountChanged/)
  await assert.rejects(readAssignments(observation.subject, undefined, signal, async () => new Response(null, { status: 409 })), /accountChanged/)
  for (const invalid of [{ claimed: undefined }, { timeoutPenalty: -1 }, { expiresAt: 'bad' }, { status: 'completed' }]) {
    await assert.rejects(readAssignments(observation.subject, undefined, signal, async () =>
      Response.json({ ...observation, tasks: [{ ...ticket, ...invalid }] })))
  }
})

test('assignment changes require an observation of the same round and never infer a debit from the clock', () => {
  const next = { ...observation, tasks: [], watch: watched }
  assert.equal(assignmentOutcome(ticket, observation), null)
  assert.equal(assignmentOutcome(ticket, { ...next, watch: { ...watched, roundId: 'b'.repeat(24) } }), null)
  assert.equal(assignmentOutcome(ticket, { ...next, tasks: [ticket] }), null)
  assert.equal(assignmentOutcome(ticket, next), 'assignmentReleased')
  assert.equal(assignmentOutcome(ticket, { ...next, watch: { ...watched, reviewed: true } }), 'assignmentAccepted')
  assert.equal(assignmentOutcome(ticket, { ...next, watch: { ...watched, reviewed: true, materialOnly: true } }), 'assignmentMaterialOnly')
  const debited = { ...watched, missedAssignments: 3 }
  assert.equal(assignmentOutcome(ticket, { ...next, watch: debited }), 'assignmentMissed')
  assert.equal(assignmentOutcome(ticket, { ...next, watch: debited, tasks: [{ ...ticket, expiresAt: '2026-12-12T15:00:00Z' }] }), 'assignmentMissed')
  const legacy = { ...ticket, timeoutPenalty: 0 as const }
  assert.equal(assignmentOutcome(legacy, next), 'assignmentExempt')
  assert.equal(assignmentOutcome({ ...legacy, claimed: false }, { ...next, tasks: [legacy] }), null)
})

test('activity login carries the fixed return destination and the current language', () => {
  for (const locale of ['zh', 'en']) {
    const url = new URL(signInHref(locale, 'agent-activity'), 'https://example.test')
    assert.equal(url.pathname, '/api/auth/nyxid/login')
    assert.deepEqual([...url.searchParams], [['lang', locale], ['returnTo', 'agent-activity']])
    assert.equal(signInHref(locale), '/api/auth/nyxid/login?lang=' + locale)
  }
})

test('the research login return is local to one tab, expires and never carries permissions', () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage')
  let value: string | null = null
  try {
    Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: {
      setItem: (_: string, at: string) => { value = at },
      getItem: () => value,
      removeItem: () => { value = null },
    } })
    assert.equal(takeResearchLogin(), false)
    rememberResearchLogin()
    assert.match(String(value), /^\d+$/)
    assert.equal(takeResearchLogin(), true)
    assert.equal(takeResearchLogin(), false)
    value = String(Date.now() - 900_000)
    assert.equal(takeResearchLogin(), false)
    Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, get() { throw new Error('denied') } })
    rememberResearchLogin()
    assert.equal(takeResearchLogin(), false)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'sessionStorage', previous)
    else Reflect.deleteProperty(globalThis, 'sessionStorage')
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

test('sign-out cannot turn ongoing work into a GitHub task across refreshes or account errors', () => {
  const initial = { session: null }
  assert.ok(!updateBrowserAccount(initial, signedOut).needsGuestChoice)
  const member = updateBrowserAccount(initial, signedIn)
  assert.equal(updateBrowserAccount(member, 'new-github-task'), member)
  for (const before of [member, updateBrowserAccount(member, 'changed'), updateBrowserAccount(member, 'unavailable')]) {
    const guest = updateBrowserAccount(before, signedOut)
    assert.ok(guest.needsGuestChoice)
    assert.ok(updateBrowserAccount(guest, signedOut).needsGuestChoice)
    const next = updateBrowserAccount(guest, 'new-github-task')
    assert.equal(next.session, signedOut)
    assert.ok(!next.needsGuestChoice)
    assert.ok(updateBrowserAccount(updateBrowserAccount(next, signedIn), signedOut).needsGuestChoice)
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

test('ORCID status uses the current browser account and rejects missing or malformed binding data', async () => {
  const signal = new AbortController().signal
  for (const orcid of [null, '0000-0002-1825-0097', '0000-0002-1694-233X']) {
    const status = await readOrcidAccount('Ada/甲', signal, async (url, init) => {
      assert.equal(url, '/api/v1/account/orcid')
      assert.equal(init?.method ?? 'GET', 'GET')
      assert.equal(init?.credentials, 'same-origin')
      assert.equal(init?.cache, 'no-store')
      assert.equal(init?.signal, signal)
      assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
      return Response.json({ enabled: false, orcid, reward: 100 })
    })
    assert.deepEqual(status, { enabled: false, orcid, reward: 100 })
  }
  for (const data of [{ enabled: true }, { enabled: 1, orcid: null }, { enabled: true, orcid: '' },
    { enabled: true, orcid: 'https://example.test' }, { enabled: true, orcid: '000X-0002-1825-0097' }]) {
    await assert.rejects(readOrcidAccount('Ada', signal, async () => Response.json({ reward: 100, ...data })))
  }
})

test('the account API must supply the reward, including zero and the legacy receipt amount', async () => {
  const signal = new AbortController().signal
  for (const orcid of [null, '0000-0002-1825-0097']) {
    const read = (reward: unknown) => readOrcidAccount('Ada', signal, async () => Response.json({ enabled: true, orcid, reward }))
    for (const reward of [0, 1, 100, 2147483647]) {
      const view = orcidAccountView(await read(reward), 'en', 'linked')
      assert.equal(view.kind, orcid ? 'linked' : 'unlinked')
      assert.equal(view.reward, reward)
    }
    for (const invalid of [undefined, null, '100', -1, 0.5, 2147483648]) await assert.rejects(read(invalid))
  }
})

test('ORCID errors and account changes never become an offer to link or a reward', async () => {
  const signal = new AbortController().signal
  for (const [status, message] of [[401, 'signedOut'], [409, 'accountChanged'], [503, 'unavailable']] as const) {
    await assert.rejects(readOrcidAccount('Ada', signal, async () => new Response(null, { status })), { message })
  }
  await assert.rejects(readOrcidAccount('Ada', signal, async () => { throw new TypeError('offline') }), /offline/)
})

test('only a confirmed ORCID iD shows a receipt, even when new links are disabled', () => {
  const orcid = '0000-0002-1825-0097'
  for (const enabled of [true, false]) {
    for (const marker of [null, 'linked', 'failed']) {
      assert.deepEqual(orcidAccountView({ enabled, orcid, reward: 100 }, 'zh', marker), {
        kind: 'linked', orcid, href: 'https://orcid.org/' + orcid, reward: 100,
      })
    }
  }
  assert.deepEqual(orcidAccountView({ enabled: false, orcid: null, reward: 100 }, 'en', 'linked'), { kind: 'disabled' })
})

test('ORCID callback markers only select fixed notices for an unlinked account', () => {
  const status = { enabled: true, orcid: null, reward: 0 }
  for (const locale of ['en', 'zh'] as const) {
    for (const [marker, notice] of [
      ['linked', 'orcidUnconfirmed'], ['cancelled', 'orcidCancelled'], ['conflict', 'orcidConflict'],
      ['failed', 'orcidFailed'], ['unavailable', 'orcidUnavailable'], ['constructor', ''], [null, ''],
    ] as const) {
      assert.deepEqual(orcidAccountView(status, locale, marker), {
        kind: 'unlinked', action: '/api/auth/orcid/start?locale=' + locale, notice, reward: 0,
      })
    }
  }
})

const defaults: PaperPreferences = { revision: 0, mode: 'doi', authorName: '', orcidSource: 'none', orcid: null }
const linkedId = '0000-0002-1825-0097'
const manualId = '0000-0002-1694-233X'

test('paper preferences use the signed-in subject and save only the chosen byline fields', async () => {
  const signal = new AbortController().signal
  const draft: PaperPreferences = { ...defaults, mode: 'paper', authorName: '　李 明  ' }
  for (const value of [
    defaults, { ...defaults, revision: 3 }, draft, { ...draft, mode: 'lean', orcidSource: 'linked', orcid: linkedId },
    ...[manualId, '000000021694233x', ' https://orcid.org/' + manualId + ' '].map(orcid =>
      ({ ...defaults, orcidSource: 'manual' as const, orcid })),
    { ...draft, orcidSource: 'manual', orcid: manualId, authorName: '𐐀'.repeat(100) },
  ] satisfies PaperPreferences[]) {
    const expected = { ...value, authorName: value.authorName.trim(), orcid: value.orcidSource === 'manual' ? manualId : value.orcid }
    const receipt = { ...expected, revision: value.revision + 1 }
    const request = (method: 'PUT' | 'GET'): typeof fetch => async (url, init) => {
      assert.equal(url, '/api/v1/account/paper-preferences')
      assert.equal(init?.method ?? 'GET', method)
      assert.equal(init?.credentials, 'same-origin')
      assert.equal(init?.cache, 'no-store')
      assert.equal(init?.signal, signal)
      const headers = new Headers(init?.headers)
      assert.equal(headers.get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
      assert.equal(headers.get('Authorization'), null)
      if (method === 'PUT') {
        assert.equal(init?.mode, 'same-origin')
        assert.equal(headers.get('Content-Type'), 'application/json')
        assert.deepEqual(JSON.parse(String(init?.body)), { ...expected, orcid: value.orcidSource === 'manual' ? manualId : null })
      } else {
        assert.equal(init?.body, undefined)
      }
      return Response.json(receipt)
    }
    assert.deepEqual(await savePaperPreferences('Ada/甲', value, signal, request('PUT')), receipt)
    assert.deepEqual(await readPaperPreferences('Ada/甲', signal, request('GET')), receipt)
  }
  assert.deepEqual(await readPaperPreferences('a', signal, async () => Response.json(defaults)), defaults)
})

test('paper preferences reject unsafe names and invalid ORCID inputs before sending anything', async () => {
  const signal = new AbortController().signal
  const request: typeof fetch = async () => assert.fail('invalid draft reached the API')
  for (const authorName of ['𐐀'.repeat(101), '\nAda', 'Ada\t', 'A\u0085', 'A\u061c', 'A\u200f', 'A\u2028', '\u202eA', 'A\u2069']) {
    await assert.rejects(savePaperPreferences('a', { ...defaults, authorName }, signal, request), /invalidName/)
  }
  for (const orcid of ['', null, '0000-0002-1825-0098', '0000-00021825-0097', 'https://example.com/' + linkedId]) {
    await assert.rejects(savePaperPreferences('a', { ...defaults, orcidSource: 'manual', orcid }, signal, request), /invalidOrcid/)
  }
  await assert.rejects(savePaperPreferences('a', { ...defaults, orcidSource: 'linked' }, signal, request), /orcidNotLinked/)
})

test('paper preferences reject invalid reads, stale or mismatched receipts and replies after account switches', async () => {
  const signal = new AbortController().signal
  const linked = { ...defaults, orcidSource: 'linked' as const, orcid: linkedId }
  const receipt = { ...linked, revision: 1 }
  const missing = { ...receipt, orcid: null }
  assert.deepEqual(await readPaperPreferences('a', signal, async () => Response.json(missing)), missing)
  for (const patch of [{ revision: -1 }, { revision: 0.5 }, { revision: 2 ** 53 }, { mode: 'other' }, { authorName: null },
    { authorName: 'A\u202e' }, { orcidSource: 'none' }, { orcidSource: 'manual', orcid: null }, { orcid: '0000-0002-1825-0098' }]) {
    await assert.rejects(readPaperPreferences('a', signal, async () => Response.json({ ...receipt, ...patch })))
  }
  for (const patch of [{ revision: 0 }, { revision: 2 }, { mode: 'lean' }, { authorName: 'Ada' },
    { orcidSource: 'manual' }, { orcid: manualId }, { orcid: null }]) {
    await assert.rejects(savePaperPreferences('a', linked, signal, async () => Response.json({ ...receipt, ...patch })), /unconfirmed/)
  }
  for (const operation of [readPaperPreferences, (subject: string, signal: AbortSignal, request: typeof fetch) =>
    savePaperPreferences(subject, linked, signal, request)]) {
    const controller = new AbortController()
    await assert.rejects(operation('a', controller.signal, async () => {
      controller.abort()
      return Response.json(receipt)
    }), { name: 'AbortError' })
    for (const [status, message] of [[401, 'signedOut'], [403, 'denied'], [409, 'accountChanged'], [503, 'unavailable']] as const) {
      await assert.rejects(operation('a', signal, async () => Response.json({ error: 'account_changed' }, { status })), { message })
    }
  }
  for (const [status, error, message] of [[409, 'paper_preferences_revision_conflict', 'conflict'],
    [400, 'invalid_author_name', 'invalidName'], [400, 'invalid_orcid', 'invalidOrcid'],
    [400, 'orcid_not_linked', 'orcidNotLinked'], [422, 'invalid', 'invalidPreferences']] as const) {
    await assert.rejects(savePaperPreferences('a', linked, signal, async () => Response.json({ error }, { status })), { message })
  }
})

test('GitHub linking and unlinking use the current subject and same-origin API', async () => {
  const urls = { status: '/api/auth/github/identity', start: '/api/auth/github/start?lang=zh&delegate=true&renew=true', unlink: '/api/auth/github/identity', stop: '/api/auth/github/delegation' }
  const methods = { status: 'GET', start: 'POST', unlink: 'DELETE', stop: 'DELETE' }
  const status = { enabled: true, identity: { githubId: '9007199254740993', login: 'ada' },
    delegation: 'renewable', renewRequested: true, accessExpiresAt: 1800000000, refreshExpiresAt: 1810000000 }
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
  assert.equal(await requestGitHubAccount('stop', 'Ada/甲', { request: requestFor('stop') }), undefined)
})

test('GitHub access can be temporary despite requesting renewal and stopping requires acknowledgement', async () => {
  await assert.rejects(requestGitHubAccount('stop', 'ada', { request: async () => Response.json({}) }))
  const status = { enabled: true, identity: { githubId: '42', login: 'ada' },
    delegation: 'temporary', renewRequested: true, accessExpiresAt: 1800000000, refreshExpiresAt: null }
  const read = (value: unknown) => requestGitHubAccount('status', 'ada', { request: async () => Response.json(value) })
  assert.deepEqual(await read(status), status)
  await assert.rejects(read({ ...status, delegation: 'unrecognized' }))
  await assert.rejects(read({ ...status, accessExpiresAt: 'immediately' }))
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

test('leaderboard participation reads the default and saves opt-out and re-entry for the signed-in subject', async () => {
  const signal = new AbortController().signal
  const initial = { githubId, participating: true, revision: 0 }
  const out = { githubId, participating: false, revision: 1 }
  const back = { githubId, participating: true, revision: 2 }
  for (const [change, expected] of [
    [undefined, initial], [{ participating: false, revision: 0 }, out], [{ participating: true, revision: 1 }, back],
  ] as const) {
    const result = await requestLeaderboardParticipation('Ada/甲', githubId, signal, change, async (url, init) => {
      assert.equal(url, '/api/v1/account/leaderboard')
      assert.equal(init?.method, change ? 'PUT' : 'GET')
      assert.equal(init?.credentials, 'same-origin')
      assert.equal(init?.cache, 'no-store')
      assert.equal(init?.signal, signal)
      const headers = new Headers(init?.headers)
      assert.equal(headers.get('X-Chrono-Expected-Subject'), 'Ada%2F%E7%94%B2')
      assert.equal(headers.get('Authorization'), null)
      if (change) {
        assert.equal(init?.mode, 'same-origin')
        assert.equal(headers.get('Content-Type'), 'application/json')
        assert.deepEqual(JSON.parse(String(init?.body)), { githubId, ...change })
      } else assert.equal(init?.body, undefined)
      return Response.json(expected)
    })
    assert.deepEqual(result, expected)
  }
})

test('leaderboard participation rejects another GitHub ID, a stale or skipped revision and unconfirmed changes', async () => {
  const signal = new AbortController().signal
  const change = { participating: false, revision: 4 }
  const reply = { githubId, participating: false, revision: 5 }
  for (const update of [undefined, change]) {
    await assert.rejects(requestLeaderboardParticipation('a', githubId, signal, update,
      async () => Response.json({ ...reply, githubId: '99' })), /github_binding_changed/)
    for (const patch of [{ participating: 'false' }, { githubId: '01' }, { revision: -1 }, { revision: 0.1 }]) {
      await assert.rejects(requestLeaderboardParticipation('a', githubId, signal, update,
        async () => Response.json({ ...reply, ...patch })))
    }
  }
  for (const patch of [{ participating: true }, { revision: 4 }, { revision: 6 }]) {
    await assert.rejects(requestLeaderboardParticipation('a', githubId, signal, change,
      async () => Response.json({ ...reply, ...patch })), /unconfirmed/)
  }
})

test('leaderboard participation distinguishes a changed session, binding, conflict and obsolete response', async () => {
  const change = { participating: true, revision: 1 }
  for (const update of [undefined, change]) {
    for (const [status, error, reason] of [
      [401, 'login_required', 'signedOut'], [409, 'account_changed', 'account_changed'],
      [409, 'github_binding_changed', 'github_binding_changed'],
      [409, 'leaderboard_settings_conflict', 'leaderboard_settings_conflict'],
      [503, 'account_changed', 'unavailable'], [409, 'unknown', 'unavailable'],
    ] as const) {
      await assert.rejects(requestLeaderboardParticipation('a', githubId, new AbortController().signal, update,
        async () => Response.json({ error }, { status })), { message: reason })
    }
    const obsolete = new AbortController()
    await assert.rejects(requestLeaderboardParticipation('a', githubId, obsolete.signal, update, async () => {
      obsolete.abort()
      return Response.json({ githubId, participating: true, revision: 2 })
    }), { name: 'AbortError' })
  }
})

test('leaderboard participation blocks duplicate saves and rereads after an uncertain write', async () => {
  const reply = Promise.withResolvers<Response>()
  const calls: string[] = []
  const states: unknown[] = []
  const editor = leaderboardEditor('a', githubId, new AbortController().signal, state => states.push(state), async (_, init) => {
    calls.push(init!.method!)
    if (init?.method === 'PUT') return reply.promise
    return Response.json({ githubId, participating: calls.length === 1, revision: calls.length === 1 ? 0 : 1 })
  })
  await editor.reload()
  const first = editor.toggle()
  const repeated = editor.toggle()
  const reload = editor.reload()
  assert.deepEqual(calls, ['GET', 'PUT'])
  assert.deepEqual(states.at(-1), { phase: 'saving', value: { githubId, participating: true, revision: 0 } })
  reply.reject(new TypeError('Connection interrupted'))
  await Promise.all([first, repeated, reload])
  assert.equal(states.at(-1), 'rankingSaveError')
  await editor.toggle()
  await editor.reload()
  assert.deepEqual(calls, ['GET', 'PUT', 'GET'])
  assert.deepEqual(states.at(-1), { phase: 'ready', value: { githubId, participating: false, revision: 1 } })
})

test('leaderboard participation clears the writable version and directs recovery to the affected identity or choice', async () => {
  for (const [status, error, expected] of [
    [401, 'login_required', 'rankingSessionChanged'], [409, 'account_changed', 'rankingSessionChanged'],
    [409, 'github_binding_changed', 'rankingBindingChanged'], [409, 'leaderboard_settings_conflict', 'rankingConflict'],
  ] as const) {
    const states: unknown[] = []
    const editor = leaderboardEditor('a', githubId, new AbortController().signal, state => states.push(state), async (_, init) =>
      init?.method === 'GET' ? Response.json({ githubId, participating: true, revision: 0 }) : Response.json({ error }, { status }))
    await editor.reload()
    await editor.toggle()
    assert.equal(states.at(-1), expected)
    const count = states.length
    await editor.toggle()
    assert.equal(states.length, count)
  }
  const states: unknown[] = []
  const editor = leaderboardEditor('a', githubId, new AbortController().signal, state => states.push(state),
    async () => new Response(null, { status: 503 }))
  await editor.reload()
  assert.equal(states.at(-1), 'rankingReadError')
})

test('leaderboard participation drops the former binding’s pending save and targets the current GitHub ID', async () => {
  const old = new AbortController()
  const reply = Promise.withResolvers<Response>()
  const states: unknown[] = []
  const publish = (state: unknown) => states.push(state)
  const first = leaderboardEditor('a', githubId, old.signal, publish, async (_, init) =>
    init?.method === 'GET' ? Response.json({ githubId, participating: true, revision: 1 }) : reply.promise)
  await first.reload()
  const saving = first.toggle()
  old.abort()
  const next = leaderboardEditor('b', '77', new AbortController().signal, publish, async (_, init) => {
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), 'b')
    if (init?.method === 'GET') return Response.json({ githubId: '77', participating: false, revision: 8 })
    assert.deepEqual(JSON.parse(String(init?.body)), { githubId: '77', participating: true, revision: 8 })
    return Response.json({ githubId: '77', participating: true, revision: 9 })
  })
  await next.reload()
  reply.resolve(Response.json({ githubId, participating: false, revision: 2 }))
  await saving
  assert.deepEqual(states.at(-1), { phase: 'ready', value: { githubId: '77', participating: false, revision: 8 } })
  await next.toggle()
  assert.deepEqual(states.at(-1), { phase: 'saved', value: { githubId: '77', participating: true, revision: 9 } })
})

const edition = {
  problem: 'L4H-20990102-120000-A1B2-SyntheticAlpha', commit: 'a'.repeat(40), title: 'A < B',
  state: 'verified', doi: '10.5281/zenodo.123',
}
const submission = { batch: 'private-batch', phase: 'completed', items: [edition] }

test('Zenodo progress uses one private GET and discards stale or unsupported responses', async () => {
  const controller = new AbortController()
  const subject = 'a/b 账户'
  let calls = 0
  const progress = await readZenodoSubmissions(subject, controller.signal, async (url, init) => {
    calls++
    assert.equal(url, '/api/v1/account/zenodo-submissions')
    assert.equal(init?.mode, 'same-origin')
    assert.equal(init?.redirect, 'error')
    assert.equal(init?.method ?? 'GET', 'GET')
    assert.equal(init?.body, undefined)
    assert.equal(init?.cache, 'no-store')
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(init?.signal, controller.signal)
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
    return Response.json({ batches: [submission, { ...submission, batch: 'empty', items: [] }] })
  })
  assert.equal(calls, 1)
  assert.deepEqual(progress, [submission])
  await assert.rejects(readZenodoSubmissions(subject, controller.signal, async () =>
    Response.json({ batches: [submission] }, { status: 202 })))
  const read = (batches: unknown) => readZenodoSubmissions(subject, controller.signal, async () => Response.json({ batches }))
  assert.deepEqual(await read([]), [])
  for (const patch of [{ phase: 'authorized' }, { batch: '' }, { items: [{ ...edition, state: 'unknown' }] },
    { items: [{ ...edition, problem: '../other' }] }, { items: [{ ...edition, commit: 'old' }] }]) {
    await assert.rejects(read([{ ...submission, ...patch }]))
  }
  for (const [status, message] of [[401, 'signedOut'], [403, 'denied'], [409, 'accountChanged'], [503, 'unavailable']] as const) {
    await assert.rejects(readZenodoSubmissions(subject, controller.signal, async () => Response.json({}, { status })), { message })
  }
  await assert.rejects(readZenodoSubmissions(subject, controller.signal, async () => {
    controller.abort()
    return Response.json({ batches: [submission] })
  }), { name: 'AbortError' })
})

test('Zenodo progress shows only the topic and verified version links, in both languages', async t => {
  const vite = await accountRenderer(t)
  const { ZenodoSubmissionList } = await vite.ssrLoadModule('/src/AccountPage.tsx')
  const states = ['pending', 'publishing', 'blocked', 'duplicate', 'uncertain', 'checking', 'verified'] as const
  const phases = ['submitted', 'paused', 'completed'] as const
  const batches = phases.map((phase, i) => ({
    batch: 'private-batch-' + i, phase,
    items: i === 0 ? states.map((state, index) => ({ ...edition, state, commit: String(index).repeat(40) }))
      : [{ ...edition, doi: i === 1 ? '10.5281/zenodo.123?redirect' : '10.5281/zenodo.0' }],
  }))
  const data = await readZenodoSubmissions('a', new AbortController().signal, async () => Response.json({ batches }))
  for (const [locale, copy] of [['en', en], ['zh', zh]] as const) {
    const render = (batches: typeof data) => renderToStaticMarkup(createElement(ZenodoSubmissionList, { locale, batches }))
    assert.equal(render([]), '')
    const html = render(data)
    assert.ok(html.includes(copy.zenodoTitle))
    for (const state of [...states, ...phases]) assert.ok(html.includes(copy[`zenodo-${state}`]), state)
    assert.ok(html.includes('href="' + problemHref(locale, edition.problem) + '"'))
    assert.ok(html.includes('A &lt; B'))
    assert.ok(html.includes('href="https://doi.org/' + edition.doi + '"'))
    assert.equal(html.match(/https:\/\/doi\.org\//g)?.length, 1)
    assert.doesNotMatch(html, /<form|<button|<input|\/api\/|private-batch|redirect|zenodo\.0/)
  }
})

test('the owner can locate the right PR, revision, withdrawal and test archive without leaking review notes', async t => {
  const vite = await accountRenderer(t)
  const { ZenodoSubmissionList } = await vite.ssrLoadModule('/src/AccountPage.tsx')
  const repository = 'lean4human-staging/' + edition.problem
  const item = { ...edition, repository, pull: 63, doi: '10.5072/zenodo.277',
    recordOrigin: 'https://sandbox.zenodo.org', reason: 'private-note' }
  const items = [item, { ...item, state: 'returned', commit: 'b'.repeat(40) },
    { ...item, state: 'approved', executionStatus: 'blocked', commit: 'c'.repeat(40) },
    { ...item, state: 'publishing', executionStatus: 'duplicate', commit: 'd'.repeat(40) },
    { ...item, state: 'uncertain', executionStatus: 'internal-debug-message', commit: 'e'.repeat(40) }]
  const batches = await readZenodoSubmissions('a', new AbortController().signal, async () =>
    Response.json({ batches: [{ ...submission, items }] }))
  for (const locale of ['zh', 'en']) {
    const html = renderToStaticMarkup(createElement(ZenodoSubmissionList, { locale, batches }))
    assert.equal(html.match(/https:\/\/sandbox\.zenodo\.org\/records\/277/g)?.length, 1)
    assert.ok(html.includes('https://github.com/' + repository + '/pull/63'))
    assert.ok(html.includes('solution-paper-' + 'b'.repeat(40)))
    assert.match(html, /\/lean4human withdraw-doi/)
    assert.match(html, /#contact-email/)
    assert.match(html, locale === 'zh' ? /归档受阻/ : /Archiving is blocked/)
    assert.match(html, locale === 'zh' ? /已有记录/ : /existing record/)
    assert.doesNotMatch(html, /doi\.org|private-note|internal-debug-message|<button/)
  }
})

async function accountRenderer(t: TestContext) {
  const vite = await createServer({
    root: dirname(import.meta.dirname), configFile: false, envDir: false,
    server: { middlewareMode: true, watch: null, ws: false }, optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  return vite
}

test('paper preferences show only confirmed binding choices and recoverable outcomes in both locales', async t => {
  const vite = await accountRenderer(t)
  const { PaperPreferencesForm } = await vite.ssrLoadModule('/src/OrcidAccount.tsx')
  for (const copy of [en, zh]) {
    const render = (state: unknown, linkedOrcid: string | null = null) =>
      renderToStaticMarkup(createElement(PaperPreferencesForm, { copy, state, linkedOrcid, change() {} }))
    const empty = render({ phase: 'ready', value: defaults })
    assert.match(empty, /id="paper-preferences"/)
    assert.match(empty, /name="authorName"[^>]*value=""/)
    assert.match(empty, /checked="" value="doi"/)
    assert.match(empty, /disabled=""[^>]*value="linked"/)
    assert.ok(empty.includes(copy.paperModeLean) && empty.includes(copy.paperModePaper) && empty.includes(copy.paperModeDoi))
    const linked = render({ phase: 'ready', value: { ...defaults, orcidSource: 'linked', orcid: linkedId } }, linkedId)
    assert.ok(linked.includes(linkedId))
    assert.doesNotMatch(linked, /disabled=""[^>]*value="linked"|name="orcid"/)
    const missing = render({ phase: 'ready', value: { ...defaults, orcidSource: 'linked' } })
    assert.ok(missing.includes(copy.paperNoLink))
    assert.match(missing, /<button[^>]*disabled/)
    const manual = { ...defaults, authorName: 'Ada', orcidSource: 'manual', orcid: manualId }
    for (const phase of ['saving', 'saved', 'invalidOrcid', 'conflict', 'saveError']) {
      const html = render({ phase, value: manual })
      assert.ok(html.includes(manualId) && html.includes('Ada'))
      assert.equal(html.includes(copy.paperSaved), phase === 'saved')
      assert.equal(html.includes(copy.paperReload), phase === 'conflict' || phase === 'saveError')
      assert.equal(html.includes('role="alert"'), !['saved', 'saving'].includes(phase))
      if (phase === 'saving') assert.match(html, /<button[^>]*disabled/)
    }
    for (const state of ['loading', 'sessionChanged', 'readError']) {
      const html = render(state, linkedId)
      assert.doesNotMatch(html, /<input/)
      assert.ok(!html.includes(linkedId) && !html.includes(copy.paperSaved))
      if (state !== 'loading') assert.ok(html.includes(state === 'sessionChanged' ? copy.check : copy.paperReload))
    }
  }
})

test('leaderboard participation offers the confirmed switch or the right recovery action in both locales', async t => {
  const vite = await accountRenderer(t)
  const { LeaderboardControl } = await vite.ssrLoadModule('/src/GitHubAccount.tsx')
  for (const copy of [en, zh]) {
    const render = (state: unknown, disabled = false) =>
      renderToStaticMarkup(createElement(LeaderboardControl, { state, copy, disabled }))
    const initial = { githubId, participating: true, revision: 0 }
    const ready = render({ phase: 'ready', value: initial })
    assert.match(ready, /role="switch"[^>]*aria-checked="true"/)
    assert.doesNotMatch(ready, /disabled/)
    const saving = render({ phase: 'saving', value: initial })
    assert.match(saving, /role="switch"[^>]*aria-checked="true"[^>]*disabled/)
    assert.match(saving, /role="status"/)
    assert.match(render({ phase: 'ready', value: initial }, true), /<button[^>]*disabled/)
    const saved = render({ phase: 'saved', value: { githubId, participating: false, revision: 1 } })
    assert.match(saved, /role="switch"[^>]*aria-checked="false"/)
    assert.ok(saved.includes(copy.rankingLeft))
    assert.ok(render({ phase: 'saved', value: { ...initial, revision: 2 } }).includes(copy.rankingJoined))
    for (const [state, action] of [
      ['rankingSessionChanged', copy.check], ['rankingBindingChanged', copy.githubRetry],
      ['rankingConflict', copy.rankingReload], ['rankingReadError', copy.rankingReload], ['rankingSaveError', copy.rankingReload],
    ] as const) {
      const error = render(state)
      assert.ok(error.includes(copy[state]) && error.includes(action))
      assert.match(error, /role="alert"/)
      assert.doesNotMatch(error, /role="switch"/)
    }
    assert.doesNotMatch(render('loading'), /role="switch"|role="alert"/)
    const unlinked = render('unlinked')
    assert.ok(unlinked.includes(copy.rankingLink))
    assert.doesNotMatch(unlinked, /role="switch"|<button/)
  }
})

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

test('overview offers one next action without dropping simultaneous restrictions, tasks or appeals', async t => {
  const vite = await accountRenderer(t)
  const { AccountOverview } = await vite.ssrLoadModule('/src/AccountHonors.tsx')
  for (const [locale, copy] of [['zh', zh], ['en', en]] as const) {
    const mine = paperHref(locale, { mine: true })
    const render = (papers: AccountHonors['papers'], target: string) => {
      const html = renderToStaticMarkup(createElement(AccountOverview, { locale, honors: { ...linkedHonors, papers }, readAt: Date.parse(verifiedAt) }))
      assert.deepEqual([...html.matchAll(/<a class="primary-button" href="([^"]+)"/g)].map(m => m[1]), [mine + target])
      for (const href of [mine, mine + '#assignment-heading', mine + '#submission-balance', mine + '#paper-cases', pageHref(locale, 'account/agent-activity')]) {
        assert.equal(html.split('href="' + href + '"').length - 1, 1, href)
      }
      return html
    }
    const restricted = render(linkedHonors.papers, '#paper-cases')
    for (const label of [copy['standing-downgraded'], 'Duplicate submission', '-1', '2026-12-11T05:00:00Z', '2026-12-10T05:00:00Z']) {
      assert.ok(restricted.includes(label), label)
    }
    const banned = render({ ...linkedHonors.papers, restriction: { status: 'banned' } }, '#paper-cases')
    assert.ok(banned.includes(copy['standing-banned']))
    assert.ok(!banned.includes(copy['standing-normal']))
    assert.ok(!banned.includes('Duplicate submission'))
    const normal = unlinkedHonors.papers
    const task = { ...linkedHonors.papers, restriction: normal.restriction, nextAssignmentExpiresAt: '2001-01-01T00:00:00Z' }
    assert.ok(render(task, '#assignment-heading').includes(copy.taskCheckDeadline))
    const future = render({ ...task, nextAssignmentExpiresAt: linkedHonors.papers.nextAssignmentExpiresAt }, '#assignment-heading')
    assert.ok(future.includes('2026-12-10T05:00:00Z'))
    assert.ok(!future.includes(copy.taskCheckDeadline))
    const undated = render({ ...task, nextAssignmentExpiresAt: undefined }, '#assignment-heading')
    assert.doesNotMatch(undated, /<time|Invalid Date|undefined/)
    assert.ok(undated.includes(copy.taskClaimed.replace('{count}', '1')))
    assert.ok(render({ ...normal, activeCases: 2, openAppeals: 1 }, '#paper-cases').includes(copy.appealsOpen.replace('{count}', '1')))
    assert.ok(render({ ...normal, activeCases: 2 }, '#paper-cases').includes(copy.casesOpen.replace('{count}', '2')))
    const idle = render(normal, '')
    assert.ok(idle.includes(copy.taskNone))
    assert.ok(idle.includes(copy.paperPendingLimit + '</dt><dd>5</dd>'))
  }
})

test('overview keeps proof credit separate, labels eight milestones and protects private receipts', async t => {
  const vite = await accountRenderer(t)
  const { AccountOverview } = await vite.ssrLoadModule('/src/AccountHonors.tsx')
  const roundId = 'a'.repeat(24)
  for (const [locale, copy] of [['zh', zh], ['en', en]] as const) {
    const render = (honors: AccountHonors) => renderToStaticMarkup(createElement(AccountOverview, { locale, honors }))
    const unlinked = render({ ...unlinkedHonors, papers: { ...unlinkedHonors.papers, acceptedRounds: 3 } })
    assert.ok(unlinked.includes(pageHref(locale, 'account/settings') + '#github-heading'))
    assert.ok(!unlinked.includes(copy.footprintProofs))
    assert.ok(unlinked.includes(copy.footprintRounds + '</dt><dd>3</dd>'))
    const empty = render(unlinkedHonors)
    assert.ok(empty.includes('tag.status=unproved'))
    assert.ok(empty.includes(paperHref(locale, {}) + '#paper-submit'))
    const linked = render({
      ...linkedHonors, proofs: { ...linkedHonors.proofs, acceptedSolutions: 0 },
      papers: { ...linkedHonors.papers, chartedEdges: { create: 1, local: 2, external: 3, derived: 4 } },
      milestones: [
        { kind: 'first_independent_review', visibility: 'private_only', at: null,
          evidence: { targetKind: 'paper_round', targetId: roundId } },
        { kind: 'first_verified_proof', visibility: 'public_named', at: verifiedAt,
          evidence: { targetKind: 'problem', targetId: proof.problemId, verdict: 'disproved' } },
        { kind: 'first_accepted_paper', visibility: 'public_pseudonymous', at: null,
          evidence: { targetKind: 'paper_round', targetId: 'b'.repeat(24) } },
      ],
    })
    assert.ok(linked.includes(pageHref(locale, 'account/contributions') + '#account-contributions-heading'))
    assert.ok(linked.includes(copy.footprintProofs + '</a></dt><dd>2</dd>'))
    assert.ok(linked.includes(copy.footprintFirst + '</dt><dd>0</dd>'))
    assert.ok(linked.includes(pageHref(locale, 'account/contributions') + '#charting-honors-heading'))
    assert.ok(linked.includes(copy.footprintEdges + '</a></dt><dd>10</dd>'))
    for (const { kind, visibility } of ALL_MILESTONE_KINDS) {
      assert.ok(linked.includes(copy[`milestone-${kind}`]), kind)
      assert.ok(linked.includes(copy[`visibility-${visibility}`]), visibility)
    }
    assert.equal(linked.split(copy.milestonePending).length - 1, 5)
    assert.equal(linked.split(copy.milestoneUndated).length - 1, 2)
    assert.equal(linked.split(pageHref(locale, 'account/agent-activity')).length - 1, 2)
    assert.ok(!linked.includes(roundId))
    assert.ok(linked.includes(problemHref(locale, proof.problemId) + '#disproofs'))
    assert.ok(linked.includes(paperHref(locale, { id: 'b'.repeat(24) })))
  }
})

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

test('honor receipts decode when present and each links one step to its evidence', async t => {
  const roundId = 'A'.repeat(4) + '0123456789abcdef0123'
  const enriched: AccountHonors = {
    ...linkedHonors,
    papers: {
      ...linkedHonors.papers, chartedEdges: { create: 1, local: 2, external: 10, derived: 4 },
      latestEvidence: { targetKind: 'paper_round', roundId, role: 'curator', title: 'Round', at: verifiedAt },
    },
    milestones: [
      { kind: 'first_verified_proof', visibility: 'public_named', at: verifiedAt,
        evidence: { targetKind: 'problem', targetId: proof.problemId, pullRequestNumber: '42', proofSha: sha, verdict: 'disproved' } },
      { kind: 'first_accepted_paper', visibility: 'public_pseudonymous', at: null, evidence: { targetKind: 'paper_round', targetId: roundId } },
      { kind: 'first_independent_review', visibility: 'private_only', at: verifiedAt, evidence: { targetKind: 'paper_round', targetId: roundId } },
    ],
  }
  const invalid = [
    { ...enriched, papers: { ...enriched.papers, chartedEdges: { create: 1 } } },
    { ...enriched, papers: { ...enriched.papers, latestEvidence: { ...enriched.papers.latestEvidence, role: 'author' } } },
    { ...enriched, milestones: [{ ...enriched.milestones[0], evidence: { targetKind: 'commit', targetId: 'x' } }] },
    { ...enriched, milestones: [{ ...enriched.milestones[0], evidence: { targetKind: 'problem', targetId: '' } }] },
  ]
  const responses = [enriched, ...invalid]
  t.mock.method(globalThis, 'fetch', async () => Response.json(responses.shift()))
  assert.deepEqual(await readAccountHonors(), { status: 'ok', honors: enriched })
  for (const value of invalid) assert.deepEqual(await readAccountHonors(), { status: 'error' }, JSON.stringify(value))

  const [proved, paper, review] = enriched.milestones.map(milestone => milestone.evidence!)
  assert.equal(honorEvidenceHref('en', proved), problemHref('en', proof.problemId) + '#disproofs')
  assert.equal(honorEvidenceHref('zh', { ...proved, verdict: 'proved' }), problemHref('zh', proof.problemId) + '#proofs')
  assert.equal(honorEvidenceHref('zh', { ...proved, verdict: undefined }), problemHref('zh', proof.problemId))
  assert.equal(honorEvidenceHref('en', paper), paperHref('en', { id: roundId.toLowerCase() }))
  assert.equal(honorEvidenceHref('en', review, 'private_only'), pageHref('en', 'account/agent-activity'))
  assert.equal(honorEvidenceHref('en', { targetKind: 'paper_activity', targetId: roundId }), pageHref('en', 'account/agent-activity'))
  assert.equal(honorEvidenceHref('en', { targetKind: 'paper_round', targetId: '../secret' }), null)
  assert.equal(honorEvidenceHref('en', { targetKind: 'problem', targetId: 'not a problem' }), null)
  const latest = enriched.papers.latestEvidence!
  assert.equal(paperEvidenceHref('zh', latest), paperHref('zh', { id: roundId.toLowerCase() }))
  for (const role of ['reviewer', 'objector'] as const) {
    assert.equal(paperEvidenceHref('en', { ...latest, role }), pageHref('en', 'account/agent-activity'))
  }
})

test('connection calls carry the deployment and the requested access', () => {
  const origin = 'https://tenant.example:8443'
  for (const copy of [en, zh]) {
    assert.equal(cliServicePrompt(copy, 'http://localhost:5173'), null)
    assert.equal(cliServicePrompt(copy, origin), copy.cliPublic.replace('{origin}', origin))
    assert.equal(cliServicePrompt(copy, origin, { id: 'shared-7' }),
      copy.cliShared.replace('{origin}', origin).replace('{id}', 'shared-7'))
    assert.equal(cliServicePrompt(copy, origin, { id: 'shared-7' }, true),
      copy.cliPapers.replace('{origin}', origin))
    assert.equal(cliServicePrompt(copy, origin, { id: 'catalog-42', catalogSlug: 'tenant' }, true),
      copy.cliCatalog.replace('{origin}', origin).replace('{slug}', 'tenant').replace('{id}', 'catalog-42'))
  }
})

test('historical disclosure lookup reads only the named receipt for the current account', async () => {
  const id = 'ea29ede8-9f1e-4874-aeef-42f4db52745f'
  const subject = 'member/one'
  const recorded = { id, revision: 2, area: 'proof', reference: 'PR 23',
    agents: [{ tool: 'Codex', model: 'unknown', role: 'translated the lemma' }] }
  const result = await readDisclosure(id, subject, undefined, async (url, options) => {
    assert.equal(url, '/api/v1/account/agent-disclosures/' + id)
    assert.equal(options?.method, 'GET')
    assert.equal(options?.credentials, 'same-origin')
    assert.equal(options?.cache, 'no-store')
    assert.equal(new Headers(options?.headers).get('X-Chrono-Expected-Subject'), 'member%2Fone')
    assert.equal(options?.body, undefined)
    return Response.json(recorded)
  })
  assert.deepEqual(result, recorded)
  const missing = async () => Response.json({ error: 'not_found' }, { status: 404 })
  await assert.rejects(readDisclosure(id, 'another-member', undefined, missing), /not_found/)
  const anotherReceipt = async () => Response.json({ ...recorded, id: '16273b09-d95c-4258-9093-9f178d5596c2' })
  await assert.rejects(readDisclosure(id, subject, undefined, anotherReceipt), /unexpected_receipt/)
})

test('visible browser presence renews one authenticated account, stops when hidden and releases in-flight work', async () => {
  let state: DocumentVisibilityState = 'hidden'
  const visibility = new class extends EventTarget {
    get visibilityState() { return state }
  }()
  let next: (() => void) | undefined
  const clock = {
    setTimeout(fn: () => void, ms: number) { assert.equal(ms, 30_000); next = fn; return 1 },
    clearTimeout() { next = undefined },
  }
  const signals: AbortSignal[] = []
  const stop = startBrowserPresence('A/甲', visibility, clock, async (url, init) => {
    assert.equal(url, '/api/v1/account/presence')
    assert.equal(init?.method, 'POST')
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(new Headers(init?.headers).get('x-chrono-expected-subject'), 'A%2F%E7%94%B2')
    signals.push(init!.signal!)
    return new Response(null, { status: 204 })
  })
  assert.equal(signals.length, 0)
  state = 'visible'
  visibility.dispatchEvent(new Event('visibilitychange'))
  await Promise.resolve()
  assert.equal(signals.length, 1)
  next!()
  assert.equal(signals.length, 2)
  state = 'hidden'
  visibility.dispatchEvent(new Event('visibilitychange'))
  await Promise.resolve()
  assert.equal(signals[1].aborted, true)
  assert.equal(next, undefined)
  state = 'visible'
  visibility.dispatchEvent(new Event('visibilitychange'))
  stop()
  await Promise.resolve()
  assert.equal(signals.length, 3)
  assert.equal(signals[2].aborted, true)
  assert.equal(next, undefined)
  visibility.dispatchEvent(new Event('visibilitychange'))
  assert.equal(signals.length, 3)
})

test('account navigation and content follow the destination, deployment and confirmed session', async t => {
  const vite = await accountRenderer(t)
  const { AccountNavigation } = await vite.ssrLoadModule('/src/useAccountShell.tsx')
  const { Account } = await vite.ssrLoadModule('/src/AccountPage.tsx')
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'location')
  Object.defineProperty(globalThis, 'location', { configurable: true, value: new URL('https://app.test/en/account') })
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'location', previous)
    else Reflect.deleteProperty(globalThis, 'location')
  })
  const paths = ['account', 'account/contributions', 'account/agent-activity', 'account/settings', 'account/agent']
  for (const locale of ['en', 'zh']) {
    for (const page of paths) {
      const render = (showService: boolean) => renderToStaticMarkup(createElement(AccountNavigation, { locale, page, showService }))
      const html = render(true)
      assert.equal(html.match(/aria-current="page"/g)?.length, 1)
      assert.ok(html.includes('href="/' + locale + '/' + page + '" aria-current="page"'))
      for (const path of paths) assert.ok(html.includes('href="/' + locale + '/' + path + '"'))
      assert.equal(render(false).includes('href="/' + locale + '/account/agent"'), page === 'account/agent')
    }
    const render = (page: string, account: object) => renderToStaticMarkup(createElement(Account, {
      page, locale, title: page, config: { name: 'Example', agentService: { id: 'example', catalogSlug: 'example' } }, account,
    }))
    const member = { session: { ...signedIn, hostedNyxID: true }, confirmedSubject: signedIn.user.subject }
    const overview = render('account', member)
    assert.match(overview, /account-honors-heading/)
    assert.doesNotMatch(overview, /github-heading|paper-preferences|registration-heading|\/admin|account-contributions-heading/)
    assert.match(render('account', { ...member, canManagePermissions: true }), /\/admin\/papers/)
    const contributions = render('account/contributions', member)
    assert.match(contributions, /account-contributions-heading/)
    assert.doesNotMatch(contributions, /github-heading|paper-preferences|registration-heading/)
    const settings = render('account/settings', member)
    for (const id of ['paper-preferences', 'orcid-heading', 'github-heading', 'research-affiliation']) assert.ok(settings.includes('id="' + id + '"'))
    assert.doesNotMatch(settings, /account-contributions-heading|registration-heading|honors-hub/)
    assert.match(render('account/agent', member), /\/api\/auth\/nyxid\/service/)
    for (const page of ['account', 'account/contributions', 'account/settings', 'account/agent']) {
      const checking = render(page, { session: member.session, checkingSession: true })
      assert.doesNotMatch(checking, /person-1|account-honors-heading|honors-hub|github-heading|paper-preferences|\/api\/auth\/nyxid\/service/)
      assert.match(render(page, { session: signedOut }), /id="nyxid-sign-in"/)
      assert.doesNotMatch(render(page, { session: { enabled: false, user: null } }), /id="nyxid-sign-in"/)
    }
  }
})

test('home prefill uses the saved byline before the binding and only reads the current account', async () => {
  const { researchBylineCandidate } = await import('./account.ts')
  const controller = new AbortController()
  const { signal } = controller
  const paths: string[] = []
  let preferences: PaperPreferences = { ...defaults, authorName: 'Luna', orcidSource: 'manual', orcid: manualId }
  let binding: string | null = linkedId
  const request: typeof fetch = async (uri, options) => {
    assert.equal(options?.method ?? 'GET', 'GET')
    assert.equal(new Headers(options?.headers).get('X-Chrono-Expected-Subject'), 'Ada')
    assert.equal(options?.signal, signal)
    paths.push(String(uri))
    if (String(uri).endsWith('paper-preferences')) return Response.json(preferences)
    if (String(uri).endsWith('/orcid')) return Response.json({ enabled: true, orcid: binding, reward: 100 })
    return Response.json({ enabled: true, identity: { githubId: '21', login: 'author21' },
      delegation: 'none', renewRequested: false, accessExpiresAt: null, refreshExpiresAt: null })
  }
  const read = () => researchBylineCandidate('Ada', signal, request)
  assert.deepEqual(await read(), { name: 'Luna', orcid: manualId })
  preferences = { ...preferences, orcidSource: 'linked', orcid: linkedId }
  assert.deepEqual(await read(), { name: 'Luna', orcid: linkedId })
  const paper = '/api/v1/account/paper-preferences'
  assert.deepEqual(paths.splice(0), [paper, paper])
  preferences = { ...defaults, authorName: 'Luna' }
  assert.deepEqual(await read(), { name: 'Luna', orcid: linkedId })
  assert.deepEqual(paths.splice(0), [paper, '/api/v1/account/orcid'])
  preferences = defaults
  assert.deepEqual(await read(), { name: 'author21', orcid: linkedId })
  assert.deepEqual(paths.splice(0), [paper, '/api/auth/github/identity', '/api/v1/account/orcid'])
  binding = null
  assert.deepEqual(await read(), { name: 'author21', orcid: '' })
  binding = '0000-0002-1825-0098'
  assert.deepEqual(await read(), { name: 'author21', orcid: '' })
  for (const endpoint of [paper, '/api/v1/account/orcid']) {
    await assert.rejects(researchBylineCandidate('Ada', signal, (uri, options) =>
      uri === endpoint ? Promise.resolve(Response.json({}, { status: 409 })) : request(uri, options)), /accountChanged/)
  }
  const unavailable = (endpoint: string) => researchBylineCandidate('Ada', signal, async (uri, options) =>
    uri === endpoint ? Response.json({}, { status: 503 }) : request(uri, options))
  assert.deepEqual(await unavailable('/api/v1/account/orcid'), { name: 'author21', orcid: '' })
  preferences = { ...defaults, orcidSource: 'manual', orcid: manualId }
  assert.deepEqual(await unavailable('/api/auth/github/identity'), { name: '', orcid: manualId })
  await assert.rejects(researchBylineCandidate('Ada', signal, async (uri, options) =>
    uri === '/api/auth/github/identity' ? Response.json({}, { status: 409 }) : request(uri, options)), /HTTP 409/)
  preferences = defaults
  await assert.rejects(researchBylineCandidate('Ada', signal, async (uri, options) => {
    if (String(uri).endsWith('/orcid')) controller.abort()
    return request(uri, options)
  }), { name: 'AbortError' })
})

test('reopening a guest mandate distinguishes an omitted byline from explicitly excluding papers', async () => {
  const { homeResearchChoice } = await import('./account.ts')
  const empty = { name: '　 ', orcid: '' }
  const selection = ['research', 'proof', 'inventory', 'paper', 'joint', 'identity', 'transfer', 'github', 'zenodo'] as const
  const blank = homeResearchChoice(selection, empty, true)
  assert.deepEqual(blank.mandate, { scopes: ['research', 'proof', 'inventory'] })
  assert.deepEqual(blank.editScopes, selection)
  const excluded = homeResearchChoice(blank.mandate.scopes, empty, true)
  assert.deepEqual(excluded.mandate, blank.mandate)
  assert.ok(!excluded.editScopes.includes('github'))
  const narrow = selection.filter(s => s !== 'inventory' && s !== 'joint' && s !== 'zenodo')
  const guest = homeResearchChoice(narrow, empty, true)
  assert.deepEqual(guest.mandate.scopes, ['research', 'proof'])
  const named = homeResearchChoice(guest.editScopes, { name: '月', orcid: '' }, true)
  assert.deepEqual(named.mandate, { scopes: narrow, byline: { name: '月', orcid: '' } })
  assert.deepEqual(homeResearchChoice(named.editScopes, empty, true), guest)
  const account = homeResearchChoice(selection, empty, false)
  assert.deepEqual(account.editScopes, blank.mandate.scopes)
})

test('returning to the home goal restores saved work without inventing a byline or replaying a copy', async () => {
  const { homeResearchChoice, homeResearchTarget } = await import('./account.ts')
  const all = ['research', 'proof', 'inventory', 'paper', 'joint', 'identity', 'transfer', 'github', 'zenodo'] as const
  const restored = homeResearchTarget(all, undefined, 0)
  assert.deepEqual(restored.current, { scopes: ['research', 'proof', 'inventory'] })
  assert.equal(restored.copyAfterSave, undefined)

  const named = homeResearchChoice(all, { name: 'River', orcid: '' }, false)
  assert.deepEqual(homeResearchTarget(all, named, 1), { current: named.mandate, copyAfterSave: 1 })
  // A notification from another tab invalidates the confirmation, even for the same scopes.
  assert.deepEqual(homeResearchTarget(all, undefined, 1), restored)
  assert.deepEqual(homeResearchTarget(['research', 'proof'], undefined, 1), {
    current: { scopes: ['research', 'proof'] }, copyAfterSave: undefined,
  })
  assert.equal(homeResearchTarget([], undefined, 1).current, undefined)
})

test('a confirmed byline resumes only with the same account and current publication consent', async t => {
  const { clearHomeResearchByline, homeResearchTarget, rememberHomeResearchByline, restoreHomeResearchByline } = await import('./account.ts')
  let stored: string | null = null
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage')
  Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: {
    setItem: (_: string, value: string) => { stored = value },
    getItem: () => stored, removeItem: () => { stored = null },
  } })
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'sessionStorage', previous)
    else Reflect.deleteProperty(globalThis, 'sessionStorage')
  })

  const scopes = ['research', 'paper', 'identity', 'transfer', 'github'] as const
  const consent = { termsDigest: 'a'.repeat(43), revision: 2, scopes: [...scopes] }
  const byline = { name: 'River', orcid: '0000-0002-1825-0097' }
  rememberHomeResearchByline('Ada', consent, byline)
  clearHomeResearchByline('Ada')
  const restored = restoreHomeResearchByline('Ada', consent)
  assert.deepEqual(restored, byline)
  assert.deepEqual(homeResearchTarget(consent.scopes, undefined, 1, restored), {
    current: { scopes: consent.scopes, byline }, copyAfterSave: undefined,
  })

  for (const changed of [
    { ...consent, revision: 3 },
    { ...consent, termsDigest: 'b'.repeat(43) },
    { ...consent, scopes: [] },
  ]) {
    rememberHomeResearchByline('Ada', consent, byline)
    assert.equal(restoreHomeResearchByline('Ada', changed), undefined)
    assert.equal(stored, null)
  }

  rememberHomeResearchByline('Ada', consent, byline)
  assert.equal(restoreHomeResearchByline('Grace', consent), undefined)
  assert.equal(stored, null)
  rememberHomeResearchByline('Ada', consent, { ...byline, orcid: 'invalid' })
  assert.equal(restoreHomeResearchByline('Ada', consent), undefined)
  rememberHomeResearchByline('Ada', consent, byline)
  clearHomeResearchByline('Grace')
  assert.equal(restoreHomeResearchByline('Ada', consent), undefined)
})

test('guest draft is limited to this tab, contains no consent and can be cleared', async () => {
  const { guestDraft, rememberGuestDraft } = await import('./account.ts')
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage')
  let stored: string | null = null
  try {
    Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: {
      setItem: (_: string, value: string) => { stored = value },
      getItem: () => stored, removeItem: () => { stored = null },
    } })
    const draft = { name: '纸舟', orcid: '' }
    rememberGuestDraft(draft)
    assert.deepEqual(guestDraft(), draft)
    assert.doesNotMatch(String(stored), /scope|confirmed|revision/)
    stored = '{"name":"Someone","orcid":"","confirmed":true}'
    assert.equal(guestDraft(), undefined)
    stored = JSON.stringify({ ...draft, name: '\u202eRiver' })
    assert.equal(guestDraft(), undefined)
    stored = JSON.stringify({ ...draft, orcid: 'invalid' })
    assert.equal(guestDraft(), undefined)
    rememberGuestDraft(undefined)
    assert.equal(stored, null)
    Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, get() { throw new Error('denied') } })
    rememberGuestDraft(draft)
    assert.equal(guestDraft(), undefined)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'sessionStorage', previous)
    else Reflect.deleteProperty(globalThis, 'sessionStorage')
  }
})

test('account-scoped consent validates the exact current decision before use', async () => {
  const { readResearchConsent, saveResearchConsent } = await import('./account.ts')
  const { default: agreement } = await import('../../api/src/research-agreement.json', { with: { type: 'json' } })
  const signal = new AbortController().signal
  const initial = { revision: 0, termsVersion: agreement.version, termsDigest: 'd'.repeat(43), scopes: [], changedAt: null, history: [] }
  const saved = { revision: 1, termsVersion: agreement.version, termsDigest: initial.termsDigest, scopes: ['research'], changedAt: 111 }
  const receipt = { ...saved, history: [saved] }
  const request: typeof fetch = async (url, options) => {
    assert.equal(url, '/api/v1/account/research-consent')
    assert.equal(options?.credentials, 'same-origin')
    assert.equal(options?.cache, 'no-store')
    assert.equal(new Headers(options?.headers).get('x-chrono-expected-subject'), encodeURIComponent('李/ab'))
    if (options?.method === 'PUT') {
      assert.deepEqual(JSON.parse(String(options.body)), { revision: 0, termsVersion: agreement.version, termsDigest: initial.termsDigest, scopes: ['research'] })
      return Response.json(receipt)
    }
    return Response.json(initial)
  }
  const read = await readResearchConsent('李/ab', signal, request)
  assert.deepEqual(await saveResearchConsent('李/ab', read, ['research'], signal, request), receipt)
  for (const patch of [{ revision: 9 }, { scopes: ['research', 'identity'] }, { termsDigest: 'x'.repeat(43) },
    { termsVersion: 'outdated' }, { scopes: ['unknown'] }, { changedAt: null }, { history: [] }]) {
    await assert.rejects(saveResearchConsent('李/ab', read, ['research'], signal, async () => Response.json({ ...receipt, ...patch })))
  }
  await assert.rejects(saveResearchConsent('李/ab', read, ['research'], signal, async () => Response.json({}, { status: 409 })))
  await assert.rejects(readResearchConsent('李/ab', signal, async () => Response.json({ ...initial, termsVersion: 'old' })))
  const stopped = new AbortController()
  await assert.rejects(saveResearchConsent('李/ab', read, ['research'], stopped.signal, async () => {
    stopped.abort()
    return Response.json(receipt)
  }))
})

const checkedInput = /<input\b[^>]*\schecked\b/

test('home and agreement render a bilingual opt-in without a public identity or implicit CMA task', async t => {
  const vite = await accountRenderer(t)
  const { ResearchConsent, ResearchAgreement } = await vite.ssrLoadModule('/src/ResearchConsent.tsx')
  for (const locale of ['zh', 'en']) {
    const guest = renderToStaticMarkup(createElement(ResearchConsent, { locale, home: true, subject: null }))
    const guestDialog = guest.match(/<dialog\b[\s\S]*?<\/dialog>/)?.[0] ?? ''
    assert.match(guestDialog, /type="checkbox"/)
    assert.match(guestDialog, /公开论文署名（选填）|Public byline \(optional\)/)
    assert.doesNotMatch(guestDialog, /<input[^>]* required/)
    assert.match(guestDialog, /留空不发表论文|Leave blank to skip publication/)
    assert.match(guestDialog, /确认授权并复制目标|Confirm and copy/)
    assert.doesNotMatch(guest.replace(guestDialog, ''), /<input|ORCID|<fieldset|\/api\/auth/)
    const panel = renderToStaticMarkup(createElement(ResearchConsent, { locale, home: true, subject: 'private-owner' }))
    const dialog = panel.match(/<dialog\b[\s\S]*?<\/dialog>/)?.[0] ?? ''
    const home = panel.replace(dialog, '')
    assert.match(home, /aria-haspopup="dialog"/)
    assert.doesNotMatch(home, /<fieldset|<summary|type="checkbox"|ORCID/)
    for (const view of [guest, panel]) {
      assert.doesNotMatch(view, checkedInput)
      assert.doesNotMatch(view, /\/triggers\/|0000-000|researchConsentRevision|private-owner/)
      assert.match(view, /在你阅读前|before you read/)
      assert.doesNotMatch(view, /href="https:\/\/cma\.nyxid\.ai\//)
    }
    assert.equal(dialog.match(/type="checkbox"/g)?.length, 1)
    assert.doesNotMatch(dialog, /<dialog[^>]* open/)
    assert.match(dialog, /aria-expanded="false"/)
    assert.ok(dialog.includes('/' + locale + '/papers#contribution-terms'))
    for (const literal of ['CC BY 4.0', 'GitHub', 'Zenodo', 'DOI', 'ORCID']) assert.ok(dialog.includes(literal))
    assert.doesNotMatch(dialog, /The Omega Institute/)
    const settings = renderToStaticMarkup(createElement(ResearchConsent, { locale, subject: 'private-owner' }))
    const settingsDialog = settings.match(/<dialog\b[\s\S]*?<\/dialog>/)?.[0] ?? ''
    assert.equal(settingsDialog.match(/type="checkbox"/g)?.length, 1)
    assert.doesNotMatch(settingsDialog, checkedInput)
    assert.doesNotMatch(settingsDialog, /<dialog[^>]* open|<fieldset|Confirm and copy|复制目标/)
    assert.match(settingsDialog, /在你阅读前|before you read/)
    assert.match(settingsDialog, /Save authorization|保存授权/)
    assert.match(settingsDialog, /Customize|自定义范围/)
    assert.doesNotMatch(settings.replace(settingsDialog, ''), /type="checkbox"|<fieldset|<details open|private-owner/)
    assert.match(settings, /id="research-consent"[^>]*aria-labelledby="research-consent-heading"/)
    assert.match(settings, /<h2 id="research-consent-heading"/)
    const terms = renderToStaticMarkup(createElement(ResearchAgreement, { locale }))
    for (const literal of ['2026-12-30.2', 'ChronoAI Pte. Ltd.', 'The Omega Institute', 'CC0', 'contact@lean4human.org', 'authorize-doi']) {
      assert.ok(terms.includes(literal))
    }
  }
})

test('home always offers a copyable ongoing research goal without assuming consent in either language', async t => {
  const vite = await accountRenderer(t)
  const { AgentQuickstart } = await vite.ssrLoadModule('/src/AgentQuickstart.tsx')
  for (const locale of ['zh', 'en']) {
    const render = (subject?: string | null) => renderToStaticMarkup(createElement(AgentQuickstart, { locale, subject }))
    const guest = render(null)
    assert.match(guest, /type="checkbox"/)
    assert.match(guest, /登录|[Ss]ign in/)
    assert.ok(guest.includes('/' + locale + '/papers#contribution-terms'))
    assert.match(guest, /aria-haspopup="dialog"/)
    assert.doesNotMatch(guest, checkedInput)
    assert.doesNotMatch(guest, /<dialog[^>]* open|role="switch"|research-preview/)
    assert.doesNotMatch(render(), /type="checkbox"|\/api\/auth/)
    assert.match(render('secret-account'), /<dialog.*type="checkbox"/s)
    const signedOut = renderToStaticMarkup(createElement(AgentQuickstart, { locale, subject: null, needsGuestChoice: true }))
    for (const panel of [guest, render(), render('secret-account'), signedOut]) {
      assert.match(panel, /aria-pressed="true"[^>]*>(持续科研|Ongoing research)/)
      assert.match(panel, /只写私稿|Private draft/)
      const goal = panel.match(/<code[^>]*>([\s\S]*?)<\/code>/)?.[1] ?? ''
      assert.match(goal, /^\/goal .*lean4human-auto.*(下一项|next task)/)
      assert.match(goal, /不对外提交或公开|Do not submit or publish anything/)
      assert.doesNotMatch(goal, /我授权你|I authorize you|CC BY|Zenodo|ORCID/)
      assert.match(panel, /<button\b(?![^>]*disabled)[^>]*aria-label="(复制目标 · 持续科研|Copy goal · Ongoing research)"/)
      assert.doesNotMatch(panel, /站内任务|Site tasks|仅用 GitHub|GitHub.only|<select|secret-account|\/triggers\/|researchConsentRevision/)
    }
  }
})
