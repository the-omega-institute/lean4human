import assert from 'node:assert/strict'
import { dirname } from 'node:path'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'
import {
  claimReplyRows, dispatchSchema, latestDelivery, overviewQuery, overviewSchema, presenceSchema, researchPath,
  researchAccountLabel, researchPresencePath, researchPresenceSchema, researchPresenceView, researchSchema, researchTasks,
} from './adminPapers.ts'
import { readAccountSample } from './account.ts'
import { taskCountdown } from './paperAssignmentModel.ts'
import { expectedSubjectHeader } from './account.ts'
import {
  conditionBranches, checkManagementAccess, parsePaperSetting, requestPaperSettings, requestClaimOptions,
  requestOfficialLeaderboardSettings, requestPermissions, siteClaimValues, validClaimValue,
} from './permissions.ts'

const subject = 'user:管理'
const signal = new AbortController().signal
const publicationPath = '/api/v1/admin/publication-reviews'
const topic = 'L4H-20990102-120000-A1B2-SyntheticAlpha'
const repository = 'lean4human-staging/' + topic
const root = 'https://github.com/' + repository
const commit = 'a'.repeat(40)
const paperPdf = '%PDF-1.5 sample'
const paperTex = 'theorem'
async function publication() {
  const digest = async (text: string) => Buffer.from(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))).toString('hex')
  const pdf = { sha256: await digest(paperPdf), bytes: paperPdf.length }
  const download = root + '/releases/download/solution-paper-' + commit
  return {
    id: '1'.repeat(64), problem: topic, title: 'A proof', repository, commit, status: 'claimed', revision: 4, version: 2,
    claimedByMe: true, leaseUntil: Date.now() + 1_800_000, reason: null, pullRequest: null,
    createdAt: 1, updatedAt: 2, doi: null, history: [], rightsReady: true, rightsSource: 'standing',
    pdfUrl: download + '/paper.pdf', sourceUrl: download + '/source.zip',
    texUrl: root + '/blob/' + commit + '/paper/note.tex', evidence: 'd'.repeat(64),
    previous: { id: '0'.repeat(64), commit: 'e'.repeat(40) },
    work: {
      problem: topic, repository, commit, pdf, source: { sha256: 'b'.repeat(64), bytes: 1234 },
      proof_sha: 'c'.repeat(40), first_merge: 'd'.repeat(40), target_sha256: 'b'.repeat(64),
      tex_sha256: await digest(paperTex), first_github_id: '42', github_submitter: '44', github_pull: 7,
      authors: [{ name: 'A. Writer' }], authorship: { contributions: ['proof'], ai_use: 'none' },
      abstract_text: 'Summary', license: 'CC-BY-4.0',
    },
  }
}

test('publication filters, subject changes and refreshes use only same-origin reads', async () => {
  const { publicationQueue, publicationDetail } = await import('./publicationReview.ts')
  const item = await publication()
  const filters = new URLSearchParams({ status: 'claimed', problem: topic, edition: 'revision', before: 'next', action: 'approve' })
  const result = await publicationQueue(subject, filters, signal, async (url, init) => {
    const request = new URL(String(url), 'https://site.example')
    assert.equal(request.pathname, publicationPath)
    assert.deepEqual(Object.fromEntries(request.searchParams), { status: 'claimed', edition: 'revision', problem: topic, before: 'next' })
    assert.equal(init?.method ?? 'GET', 'GET')
    assert.equal(init?.body, undefined)
    assert.equal(init?.mode, 'same-origin')
    assert.equal(init?.redirect, 'error')
    assert.equal(init?.cache, 'no-store')
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
    return Response.json({ subject, items: [item], nextCursor: null })
  })
  assert.equal(result.items[0].commit, item.commit)
  assert.ok(!('work' in result.items[0]))
  await assert.rejects(publicationQueue(subject, filters, signal, async () =>
    Response.json({ subject: 'other', items: [item], nextCursor: null })), /accountChanged/)
  for (const [status, error, actual] of [[401, '', 'signedOut'], [403, '', 'denied'], [409, 'account_changed', 'accountChanged'],
    [409, 'publication_review_changed', 'stale'], [503, '', 'unavailable']] as const) {
    await assert.rejects(publicationDetail(subject, item.id, signal, async () =>
      Response.json({ error }, { status })), { message: actual })
  }
  for (const mismatch of [{ id: '2'.repeat(64) }, { repository: 'other/' + topic }, { work: { ...item.work, commit: '9'.repeat(40) } }]) {
    await assert.rejects(publicationDetail(subject, item.id, signal, async () => Response.json({ ...item, ...mismatch })))
  }
})

test('approval checks both pinned files, frozen target and first solution before sending one bound decision', async () => {
  const { publicationDetail, publicationOriginals, mayApprove, decidePublication } = await import('./publicationReview.ts')
  const sample = await publication()
  const review = await publicationDetail(subject, sample.id, signal, async () => Response.json(sample))
  const problem = {
    problemId: topic, repository: { url: root }, status: 'proved', tags: [], references: [], statement: 'A', leanStatement: 'B',
    target: { digest: sample.work.target_sha256 },
    acceptedSolution: { githubId: '42', login: 'first', pullRequestNumber: '3', pullRequestUrl: root + '/pull/3',
      mergeSha: sample.work.first_merge, mergeUrl: root + '/commit/' + sample.work.first_merge },
  }
  function read(pdf = paperPdf, tex = paperTex, data = problem) {
    return publicationOriginals(subject, review, 'en', signal, async (url, init) => {
      assert.equal(init?.method ?? 'GET', 'GET')
      if (url === '/api/v1/problems/' + topic + '?locale=en') return Response.json(data)
      assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
      if (url === publicationPath + '/' + sample.id + '/pdf') return new Response(pdf)
      assert.equal(url, publicationPath + '/' + sample.id + '/tex')
      return new Response(tex)
    })
  }
  await assert.rejects(read('X' + paperPdf.slice(1)))
  await assert.rejects(read(paperPdf, 'changed'))
  await assert.rejects(read(paperPdf, paperTex, { ...problem, target: { digest: 'f'.repeat(64) } }))
  await assert.rejects(read(paperPdf, paperTex, { ...problem, acceptedSolution: { ...problem.acceptedSolution, githubId: '99' } }))
  const files = await read()
  assert.equal(await files.pdf.text(), paperPdf)
  assert.equal(files.tex, paperTex)
  assert.ok(mayApprove(review, files, files.pdf))
  assert.ok(!mayApprove(review, files, undefined))
  for (const patch of [{ leaseUntil: Date.now() }, { rightsReady: false }, { claimedByMe: false },
    { work: { ...review.work, authorship: undefined } }, { work: { ...review.work, license: undefined } },
    { revision: 5 }, { commit: 'f'.repeat(40) }, { status: 'superseded' }]) {
    assert.ok(!mayApprove({ ...review, ...patch }, files, files.pdf))
  }
  const decision = { action: 'approve', rightsVerified: true, evidence: 'p. 3 and proof verified' } as const
  let sent = 0
  const write: typeof fetch = async (url, init) => {
    sent++
    assert.equal(url, publicationPath + '/' + review.id)
    assert.equal(init?.method, 'POST')
    assert.equal(init?.redirect, 'error')
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
    const { requestId, ...body } = JSON.parse(String(init?.body))
    assert.match(requestId, /^[a-f0-9-]{36}$/)
    assert.deepEqual(body, { revision: 4, ...decision, expectedRightsDigest: sample.evidence })
    return Response.json({ ...sample, revision: 5, status: 'approved', claimedByMe: false,
      receipt: { ...decision, requestId, revision: 5, at: 3, actor: 'browser:' + subject } })
  }
  for (const invalid of [{ ...decision, rightsVerified: false }, { ...decision, evidence: ' ' }, { action: 'reject' },
    { action: 'return', reason: 'repair', pullRequest: 'https://github.com/other/repo/pull/1' }] as const) {
    await assert.rejects(decidePublication(subject, review, invalid, signal, files, files.pdf, write))
  }
  await assert.rejects(decidePublication(subject, review, decision, signal, undefined, undefined, write))
  for (const evidence of [null, undefined, '', 'authorization', 'D'.repeat(64), 'd'.repeat(63), sample.evidence + '\n']) {
    const unbound = { ...review, evidence }
    assert.equal(mayApprove(unbound, files, files.pdf), false)
    await assert.rejects(decidePublication(subject, unbound, decision, signal, files, files.pdf, write), /incomplete/)
  }
  assert.equal(sent, 0)
  const approved = await decidePublication(subject, review, decision, signal, files, files.pdf, write)
  assert.equal(sent, 1)
  assert.equal(approved.status, 'approved')
  assert.equal(approved.doi, null)
  assert.equal(approved.receipt.action, 'approve')
  let staleCalls = 0
  await assert.rejects(decidePublication(subject, review, decision, signal, files, files.pdf, async (_url, init) => {
    staleCalls++
    assert.equal(JSON.parse(String(init?.body)).expectedRightsDigest, sample.evidence)
    return Response.json({ error: 'publication_review_changed' }, { status: 409 })
  }), /stale/)
  assert.equal(staleCalls, 1)
  await assert.rejects(decidePublication(subject, review, decision, signal, files, files.pdf,
    async () => Response.json({ ...sample, revision: 5, status: 'approved',
      receipt: { ...decision, requestId: crypto.randomUUID(), revision: 5, at: 3, actor: 'browser:' + subject } })))
  await assert.rejects(decidePublication(subject, review, decision, signal, files, files.pdf,
    async () => Response.json({ ...sample, id: '2'.repeat(64), revision: 5, status: 'approved' })))
})

test('a full queue page needs one request with no manuscript downloads', async t => {
  const { publicationQueue } = await import('./publicationReview.ts')
  const item = await publication()
  const items = Array.from({ length: 30 }, (_, i) => ({ ...item, id: String(i).padStart(64, '0'),
    version: 1, work: undefined, history: undefined, evidence: undefined, rightsSource: undefined }))
  const body = JSON.stringify({ subject, items, nextCursor: items[29].id })
  let calls = 0
  const times = []
  for (let i = 0; i < 40; i++) {
    const start = performance.now()
    const queue = await publicationQueue(subject, new URLSearchParams(), signal, async url => {
      assert.equal(url, publicationPath)
      calls++
      return new Response(body)
    })
    times.push(performance.now() - start)
    assert.equal(queue.items.length, 30)
    assert.equal(queue.nextCursor, items[29].id)
    assert.deepEqual(queue.items[0].previous, item.previous)
  }
  assert.equal(calls, 40)
  t.diagnostic('DOI review queue, mock fetch + parse, 30 rows × 40 reads, P95 ms ' + times.sort((a, b) => a - b)[37])
})

test('revision handoff can return with page references before editing, then link a PR in that repository', async () => {
  const { decidePublication, publicationActions } = await import('./publicationReview.ts')
  const sample = await publication()
  const reason = 'PDF p. 3: missing hypothesis'
  const pullRequest = root + '/pull/47'
  for (const [action, status] of [['hold', 'needs_evidence'], ['return', 'returned'], ['reject', 'rejected']]) {
    const result = await decidePublication(subject, sample, { action, reason }, signal, undefined, undefined, async (_url, init) => {
      const body = JSON.parse(String(init?.body))
      assert.equal(body.action, action)
      assert.equal(body.reason, reason)
      assert.equal(body.rightsVerified, undefined)
      assert.equal(body.expectedRightsDigest, undefined)
      return Response.json({ ...sample, status, reason, revision: 5, claimedByMe: false,
        receipt: { ...body, revision: 5, at: 3, actor: 'browser:' + subject } })
    })
    assert.equal(result.status, status)
    assert.equal(publicationActions(result).includes('approve'), false)
    if (action !== 'return') continue
    const linked = await decidePublication(subject, result, { action, reason, pullRequest }, signal, undefined, undefined,
      async (_url, init) => {
        assert.equal(JSON.parse(String(init?.body)).pullRequest, pullRequest)
        return Response.json({ ...result, revision: 6, pullRequest,
          receipt: { ...JSON.parse(String(init?.body)), revision: 6, at: 4, actor: 'browser:' + subject } })
      })
    assert.equal(linked.pullRequest, pullRequest)
    assert.deepEqual(publicationActions(linked), ['return'])
  }
  assert.deepEqual(publicationActions({ ...sample, status: 'approved' }), ['cancel'])
  assert.deepEqual(publicationActions({ ...sample, status: 'verified' }), [])
})

test('claim, release and stop use the latest revision and require a receipt from this browser account', async () => {
  const { decidePublication } = await import('./publicationReview.ts')
  const sample = await publication()
  for (const [status, action, next] of [['pending', 'claim', 'claimed'], ['claimed', 'release', 'pending'],
    ['publishing', 'cancel', 'revoked']] as const) {
    const current = { ...sample, status }
    const send = (actor: string) => decidePublication(subject, current, { action, reason: 'Duplicate release' },
      signal, undefined, undefined, async (_url, init) => {
        const body = JSON.parse(String(init?.body))
        assert.equal(body.revision, 4)
        assert.equal(body.action, action)
        assert.equal(body.reason, action === 'cancel' ? 'Duplicate release' : undefined)
        return Response.json({ ...sample, revision: 5, status: next, receipt: { ...body, revision: 5, at: 3, actor } })
      })
    assert.equal((await send('browser:' + subject)).status, next)
    await assert.rejects(send('browser:somebody-else'))
  }
})

test('the review screen links immutable originals, previous edition and the source edit only after return', async t => {
  const vite = await renderServer(t)
  const { PublicationEdition } = await vite.ssrLoadModule('/src/PublicationDesk.tsx')
  const row = await publication()
  for (const locale of ['en', 'zh']) {
    const render = (patch = {}) => renderToStaticMarkup(createElement(PublicationEdition, {
      review: { ...row, ...patch }, locale, subject, query: new URLSearchParams(),
    }))
    const html = render()
    for (const source of [row.pdfUrl, row.texUrl, row.sourceUrl, root + '/compare/' + row.previous.commit + '...' + row.commit,
      root + '/pull/7', root + '/commit/' + row.work.proof_sha]) assert.ok(html.includes(source), source)
    assert.match(html, /A\. Writer/)
    assert.doesNotMatch(html, /\/edit\//)
    assert.match(render({ evidence: 'unverified' }), locale === 'zh' ? /授权依据不完整/ : /Authorization is incomplete/)
    const personal = render({ submitterRef: 'abcde1234567', work: { ...row.work, github_pull: undefined, github_submitter: undefined } })
    assert.match(personal, /abcde1234567/)
    assert.doesNotMatch(personal, /\/pull\/7/)
    assert.match(html, /<button[^>]*disabled=""[^>]*>(Approve for archiving|批准归档)/)
    const returned = render({ status: 'returned', reason: 'p. 3', pullRequest: 'https://unrelated.example/pull/1' })
    assert.match(returned, /p\. 3/)
    assert.ok(returned.includes(root + '/edit/main/paper/note.tex'))
    assert.ok(returned.includes('https://github.com/lean4human/problems-problems/issues?q=' + topic))
    assert.doesNotMatch(returned, /unrelated\.example/)
    const approved = render({ status: 'approved', doi: '10.5281/zenodo.1' })
    assert.match(approved, locale === 'zh' ? /待归档/ : /awaiting archiving/)
    assert.doesNotMatch(approved, /zenodo\.1|\/edit\//)
    const resume = locale === 'zh' ? '核对并恢复原请求' : 'Check and resume original request'
    assert.ok(!approved.includes(resume))
    const uncertain = render({ status: 'uncertain', executionStatus: 'checking' })
    assert.ok(uncertain.includes(resume))
    assert.doesNotMatch(uncertain, /<textarea|disabled=""[^>]*>(核对并恢复原请求|Check and resume original request)/)
    assert.match(uncertain, locale === 'zh' ? /不会重发/ : /will not be sent again/)
    const blocked = render({ status: 'approved', executionStatus: 'blocked' })
    assert.ok(blocked.includes(resume))
    assert.match(blocked, locale === 'zh' ? /归档受阻/ : /Archiving is blocked/)
    assert.doesNotMatch(blocked, /disabled=""[^>]*>(核对并恢复原请求|Check and resume original request)/)
    const reconciling = render({ status: 'uncertain', executionStatus: 'reconciling' })
    assert.match(reconciling, locale === 'zh' ? /正在核对原请求/ : /Checking the original request/)
    assert.ok(!reconciling.includes(resume))
    assert.ok(!render({ status: 'verified', executionStatus: 'blocked' }).includes(resume))
  }
})

test('resume checks the original archive request only for recoverable work and never retries an unknown write', async () => {
  const { publicationActions, publicationDetail, publicationQueue, decidePublication } = await import('./publicationReview.ts')
  const sample = await publication()
  for (const status of ['approved', 'publishing', 'uncertain', 'pending', 'returned', 'rejected', 'verified', 'revoked']) {
    for (const executionStatus of [null, undefined, 'blocked', 'duplicate', 'checking', 'uncertain', 'queued', 'publishing', 'reconciling']) {
      const row = { ...sample, status, executionStatus }
      const review = await publicationDetail(subject, row.id, signal, async () => Response.json(row))
      const expected = ['approved', 'publishing', 'uncertain'].includes(status)
        && ['blocked', 'duplicate', 'checking', 'uncertain'].includes(executionStatus)
      assert.equal(publicationActions(review).includes('resume'), expected, status + '/' + executionStatus)
    }
  }
  const row = { ...sample, status: 'uncertain', executionStatus: 'checking' }
  const queue = await publicationQueue(subject, new URLSearchParams(), signal, async () =>
    Response.json({ subject, items: [row], nextCursor: null }))
  assert.equal(queue.items[0].executionStatus, 'checking')
  const action = { action: 'resume', reason: 'do not transmit', rightsVerified: true, evidence: 'do not transmit' }
  let writes = 0
  const send = (review: typeof row, fail: boolean) => decidePublication(subject, review, action, signal, undefined, undefined,
    async (url, init) => {
      writes++
      assert.equal(url, publicationPath + '/' + sample.id)
      assert.equal(init?.method, 'POST')
      const { requestId, ...body } = JSON.parse(String(init?.body))
      assert.deepEqual(body, { action: 'resume', revision: 4 })
      if (fail) throw new Error('unknown request outcome')
      return Response.json({ ...row, revision: 5, executionStatus: 'reconciling', receipt: {
        action: 'resume', revision: 5, requestId, at: 4, actor: 'browser:' + subject,
      } })
    })
  await assert.rejects(send({ ...row, status: 'verified' }, false), /stale/)
  assert.equal(writes, 0)
  await assert.rejects(send(row, true), /unknown request outcome/)
  assert.equal(writes, 1)
  const recovered = await send({ ...row, status: 'approved', executionStatus: 'blocked' }, false)
  assert.equal(recovered.receipt.action, 'resume')
  assert.equal(publicationActions(recovered).includes('resume'), false)
  assert.equal(writes, 2)
})

test('reviewer notes survive a same-account recheck only for the exact edition and decision revision', async t => {
  const vite = await renderServer(t)
  const { PublicationEdition } = await vite.ssrLoadModule('/src/PublicationDesk.tsx')
  const row = await publication()
  const draft = { subject, id: row.id, commit, revision: row.revision, note: 'p. 2: source needed', pull: root + '/pull/91' }
  const render = (patch = {}) => renderToStaticMarkup(createElement(PublicationEdition, {
    review: row, locale: 'en', subject, query: new URLSearchParams(), draft: { ...draft, ...patch },
  }))
  const html = render()
  assert.ok(html.includes(draft.note))
  assert.ok(html.includes(draft.pull))
  assert.doesNotMatch(html, /checked=""/)
  for (const patch of [{ subject: 'new account' }, { commit: 'c'.repeat(40) }, { revision: 9 }, { id: 'a'.repeat(64) }]) {
    const other = render(patch)
    assert.ok(!other.includes(draft.note))
    assert.ok(!other.includes(draft.pull))
  }
})

const review = {
  id: 'review', defaultRoles: ['admin'], roles: [], overridden: true,
  defaultAgentRoles: [], agentRoles: [], agentRolesOverridden: false,
  serviceAccountScope: 'app:review', serviceAccountSubjects: [],
}
const policy = {
  organizationId: 'org-a', currentRole: 'admin', roles: ['admin', 'member', 'viewer'],
  revision: 2, subject, actions: [review],
}

test('navigation requires a live administrator policy for the requested subject', async () => {
  const response = (data: unknown, status = 200) => async () => Response.json(data, { status })
  assert.equal(await checkManagementAccess(subject, signal, response(policy)), true)
  for (const read of [
    response({ ...policy, subject: 'another account' }),
    response({ ...policy, currentRole: 'member' }),
    response({ ...policy, currentRole: 'viewer' }),
    response({ subject, currentRole: 'admin' }),
    response({}, 401), response({}, 403), response({}, 404), response({}, 503),
    async () => { throw new TypeError('Failed to fetch') },
  ]) {
    assert.equal(await checkManagementAccess(subject, signal, read), false)
  }
  const obsolete = new AbortController()
  assert.equal(await checkManagementAccess(subject, obsolete.signal, async () => {
    obsolete.abort()
    return Response.json(policy)
  }), false)
})

test('reads current effective roles and allows an empty rule to deny every role', async () => {
  const result = await requestPermissions(subject, signal, undefined, async (url, options) => {
    assert.equal(url, '/api/v1/admin/permissions')
    assert.equal(options?.method, 'GET')
    assert.equal(options?.credentials, 'same-origin')
    assert.equal(options?.cache, 'no-store')
    return Response.json(policy)
  })
  assert.deepEqual(result, policy)
})

test('writes an override or restores defaults for the observed revision and signed-in subject', async () => {
  for (const roles of [null, [], ['member']]) {
    const change = { organizationId: 'org-a', revision: 2, action: 'review', roles }
    const updated = { ...policy, revision: 3, actions: [
      { ...review, roles: roles ?? ['admin'], overridden: roles !== null },
    ] }
    const received = await requestPermissions(subject, signal, change, async (url, options) => {
      assert.equal(url, '/api/v1/admin/permissions')
      assert.equal(options?.method, 'PUT')
      assert.equal(new Headers(options?.headers).get('Content-Type'), 'application/json')
      assert.deepEqual(JSON.parse(String(options?.body)), { organizationId: 'org-a', revision: 2, action: 'review', roles, subject })
      return Response.json(updated)
    })
    assert.deepEqual(received, updated)
  }
})

test('consumes policy responses only for the signed-in subject and declared roles', async () => {
  await assert.rejects(requestPermissions(subject, signal, undefined,
    async () => Response.json({ ...policy, subject: 'other' })), /accountChanged/)
  await assert.rejects(requestPermissions(subject, signal, undefined,
    async () => Response.json({ ...policy, roles: ['viewer'] })), /unavailable/)
  await assert.rejects(requestPermissions(subject, signal, undefined,
    async () => Response.json({ ...policy, actions: [{ ...policy.actions[0], roles: ['other'] }] })), /unavailable/)
})

test('saves independent Agent Key roles and rejects an acknowledgement for another rule', async () => {
  const base = { organizationId: 'org-a', revision: 2, action: 'review' }
  const update = { ...base, agentRoles: ['member'] }
  const saved = { ...review, agentRoles: ['member'], agentRolesOverridden: true }
  const result = await requestPermissions(subject, signal, update, async (_url, init) => {
    assert.deepEqual(JSON.parse(String(init?.body)), { ...update, subject })
    return Response.json({ ...policy, actions: [saved] })
  })
  assert.deepEqual(result.actions[0].roles, [])
  assert.deepEqual(result.actions[0].agentRoles, ['member'])
  for (const row of [review, { ...saved, agentRolesOverridden: false }]) {
    await assert.rejects(requestPermissions(subject, signal, update,
      async () => Response.json({ ...policy, actions: [row] })), /saveFailed/)
  }
  await assert.rejects(requestPermissions(subject, signal, { ...update, roles: [] },
    async () => Response.json({ ...policy, actions: [{ ...saved, roles: ['member'] }] })), /saveFailed/)
  for (const value of [null, []]) {
    const reply = { ...review, agentRolesOverridden: value !== null }
    await requestPermissions(subject, signal, { ...base, agentRoles: value },
      async () => Response.json({ ...policy, actions: [reply] }))
  }
})

test('disabling or restoring DOI review requires the matching Agent role receipt without rewriting conditions', async () => {
  for (const value of [null, []]) {
    const change = { organizationId: 'org-a', revision: 2, action: 'paper.publication-review', agentRoles: value }
    const reply = {
      ...review, id: change.action, defaultAgentRoles: ['admin'], agentRoles: value ?? ['admin'],
      agentRolesOverridden: value !== null, supportsProxyCondition: true, proxyCondition: { groups: ['review-team'] },
    }
    const confirmed = await requestPermissions(subject, signal, change, async (_url, init) => {
      assert.deepEqual(JSON.parse(String(init?.body)), { ...change, subject })
      return Response.json({ ...policy, actions: [reply] })
    })
    assert.deepEqual(confirmed.actions[0], reply)
    const wrong = { ...reply, agentRoles: value === null ? [] : ['admin'] }
    await assert.rejects(requestPermissions(subject, signal, change,
      async () => Response.json({ ...policy, actions: [wrong] })), /saveFailed/)
  }
})

test('the DOI review editor shows only personal administrator access and preserves signed conditions in both languages', async t => {
  const vite = await renderServer(t)
  const { RuleEditor } = await vite.ssrLoadModule('/src/PermissionsPage.tsx')
  const { messages } = await vite.ssrLoadModule('/src/messages.ts')
  const service = '12345678-1234-1234-1234-123456789abc'
  const action = {
    ...review, id: 'paper.publication-review', defaultAgentRoles: ['admin'], agentRoles: ['admin'],
    serviceAccountSubjects: [service], verifiedServiceAccountSubjects: [service],
    supportsProxyCondition: true, proxyCondition: { groups: ['review-team'] },
  }
  for (const locale of ['en', 'zh']) {
    const copy = messages(locale, 'permissions')
    const render = (item: typeof action, saving = false) => renderToStaticMarkup(createElement(RuleEditor, {
      copy, locale, action: item, policy: { ...policy, actions: [item] }, saving,
    }))
    for (const [roles, selected] of [
      [null, 'inherit'], [[], 'deny'], [['member'], 'deny'], [['admin', 'viewer'], 'saved'],
    ] as const) {
      const item = { ...action, agentRoles: roles ? [...roles] : ['admin'], agentRolesOverridden: roles !== null }
      const html = render(item)
      assert.doesNotMatch(html, /name="webRoles"|service-account-condition/)
      assert.ok(!html.includes(service) && !html.includes(copy['role.member']) && !html.includes(copy['role.viewer']))
      const choices = html.match(/<input[^>]*name="agentRoles"[^>]*>/g) ?? []
      assert.equal(choices.length, selected === 'saved' ? 3 : 2)
      assert.deepEqual(choices.filter(tag => tag.includes('checked')).map(tag => tag.match(/value="([^"]+)"/)?.[1]), [selected])
      const preview = html.split('class="permission-preview"')[1]
      assert.ok(preview.includes('review-team'))
      assert.match(preview, locale === 'zh' ? /当前组织管理员/ : /current organization administrators/i)
      assert.match(preview, selected === 'deny' ? /已禁用|disabled/i :
        selected === 'inherit' ? /默认继承|inherits/ : /单独允许|explicitly allowed/)
      assert.match(html, locale === 'zh' ? /禁用 Agent 审核/ : /Disable Agent review/)
      if (roles) assert.match(html, locale === 'zh' ? /恢复默认/ : /Restore default/)
      assert.match(html, /<button[^>]*disabled[^>]*>(?:保存权限|Save permissions)/)
    }
    assert.match(render(action, true), /<fieldset disabled/)
    const other = render({ ...action, id: 'problem.review' })
    assert.match(other, /name="webRoles"/)
    assert.ok(other.includes(service) && other.includes(copy['role.member']))
  }
})

test('reports stale revisions, session changes and authorization failures for recovery', async () => {
  const cases = [
    [401, 'login_required', 'signInRequired'], [403, 'denied', 'denied'], [404, 'unconfigured', 'unconfigured'],
    [409, 'policy_conflict', 'conflict'], [409, 'account_changed', 'accountChanged'], [503, 'unavailable', 'saveFailed'],
  ] as const
  for (const [status, error, reason] of cases) {
    await assert.rejects(requestPermissions(subject, signal, { organizationId: 'org-a', revision: 2, action: 'review', roles: [] },
      async () => Response.json({ error }, { status })), { message: reason })
  }
})

test('editing round-trips compound and legacy conditions, preserves untouched conditions and can clear all conditions', async () => {
  for (const condition of [undefined, null, { claim: 'groups' as const, value: 'publication' },
    { groups: ['review', 'publish'], permissions: ['draft:publish'] },
    { anyOf: [{ groups: ['editors'], permissions: ['draft.write'] }, { groups: ['on-call'], permissions: ['release.approve'] }] }]) {
    const change = { organizationId: 'org-a', revision: 2, action: 'review', roles: [],
      ...(condition !== undefined && { proxyCondition: condition }) }
    const data = { ...policy, actions: [{ ...policy.actions[0], supportsProxyCondition: true, proxyCondition: condition ?? null }] }
    const result = await requestPermissions(subject, signal, change, async (_url, options) => {
      const edit = JSON.parse(String(options?.body))
      assert.equal(Object.hasOwn(edit, 'proxyCondition'), condition !== undefined)
      assert.deepEqual(edit.proxyCondition, condition)
      return Response.json(data)
    })
    assert.deepEqual(result.actions[0].proxyCondition, condition ?? null)
  }
})

test('reads an action’s registered scope and confirms grants and revocation for that action', async () => {
  const id = 'df3b4c30-82ec-46bc-987f-e963fc340408'
  const actions = [
    { ...policy.actions[0], id: 'jobs.execute', serviceAccountScope: 'jobs:run', serviceAccountSubjects: [id] },
    { ...policy.actions[0], id: 'tasks.inspect', serviceAccountScope: 'tasks:inspect', serviceAccountSubjects: [] },
    policy.actions[0],
  ]
  const initial = await requestPermissions(subject, signal, undefined, async () => Response.json({ ...policy, actions }))
  assert.deepEqual(initial.actions, actions)

  for (const [action, expected] of [[actions[1], [id]], [actions[0], []]] as const) {
    const change = { organizationId: policy.organizationId, action: action.id, revision: 2, roles: [], serviceAccountSubjects: [...expected] }
    const saved = actions.map(row => row.id === action.id ? { ...row, serviceAccountSubjects: expected } : row)
    const result = await requestPermissions(subject, signal, change, async (_url, options) => {
      assert.deepEqual(JSON.parse(String(options?.body)), { ...change, subject })
      return Response.json({ ...policy, revision: 3, actions: saved })
    })
    assert.deepEqual(result.actions, saved)
    await assert.rejects(requestPermissions(subject, signal, change,
      async () => Response.json({ ...policy, actions })), /saveFailed/)
  }
})

test('service account editing requires a registered scope and an exact list of distinct account IDs', async () => {
  const account = 'df3b4c30-82ec-46bc-987f-e963fc340408'
  const registered = { serviceAccountScope: 'jobs:run', serviceAccountSubjects: [account] }
  for (const props of [
    { serviceAccountSubjects: undefined }, { serviceAccountScope: undefined },
    ...[null, false, '', 'jobs:run roles', 'jobs:run\n', 'invalid"scope', 'invalid\\scope']
      .map(serviceAccountScope => ({ ...registered, serviceAccountScope })),
    ...[null, account, [account, account], ['sa_client'], [account.toUpperCase()], [account + '\n'], [1]]
      .map(serviceAccountSubjects => ({ ...registered, serviceAccountSubjects })),
  ]) {
    await assert.rejects(requestPermissions(subject, signal, undefined,
      async () => Response.json({ ...policy, actions: [{ ...policy.actions[0], ...props }] })), /unavailable/)
  }
})

test('registers an eligible account without granting access and confirms what the server saved', async () => {
  const account = 'df3b4c30-82ec-46bc-987f-e963fc340408'
  const action = { ...policy.actions[0], serviceAccountScope: 'jobs:run', serviceAccountSubjects: [] }
  const change = { organizationId: policy.organizationId, revision: 2, action: action.id, roles: [],
    verifiedServiceAccountSubjects: [account] }
  const stored = { ...action, verifiedServiceAccountSubjects: [account] }
  const read = (row: object) => async () => Response.json({ ...policy, actions: [row] })
  const updated = await requestPermissions(subject, signal, change, async (_url, options) => {
    assert.deepEqual(JSON.parse(String(options?.body)), { ...change, subject })
    return Response.json({ ...policy, actions: [stored] })
  })
  assert.deepEqual(updated.actions[0], stored)
  await assert.rejects(requestPermissions(subject, signal, change, read({ ...stored, verifiedServiceAccountSubjects: [] })), /saveFailed/)
  for (const invalid of [[account, account], ['invalid']]) {
    await assert.rejects(requestPermissions(subject, signal, undefined, read({ ...action, verifiedServiceAccountSubjects: invalid })), /unavailable/)
  }
  await assert.rejects(requestPermissions(subject, signal, undefined, read({
    ...policy.actions[0], serviceAccountScope: undefined, verifiedServiceAccountSubjects: [],
  })), /unavailable/)
})

test('invalid identity conditions cannot be displayed as an unrestricted operation', async () => {
  for (const props of [
    { supportsProxyCondition: false, proxyCondition: { claim: 'groups', value: 'review' } },
    { supportsProxyCondition: true },
    ...[{}, [], { anyOf: [] }, { anyOf: [null] }, { anyOf: [{}] }, { anyOf: [{ groups: [] }] },
      { anyOf: [{ claim: 'groups', value: 'review' }] }, { anyOf: [{ anyOf: [{ groups: ['x'] }] }] },
      { anyOf: [{ groups: ['x'] }], permissions: ['p'] }, { groups: [] }, { groups: 'review' }, { groups: ['review', 7] },
      { groups: ['review'], other: ['x'] }, { groups: ['review'], claim: 'groups', value: 'review' },
    ].map(proxyCondition => ({ supportsProxyCondition: true, proxyCondition })),
    { supportsProxyCondition: true, proxyCondition: { claim: 'sub', value: 'review' } },
    ...['', ' review', 'group\nname', '组'.repeat(86)].map(value => ({
      supportsProxyCondition: true, proxyCondition: { claim: 'roles', value },
    })),
  ]) {
    await assert.rejects(requestPermissions(subject, signal, undefined,
      async () => Response.json({ ...policy, actions: [{ ...policy.actions[0], ...props }] })), /unavailable/)
  }
})

test('only claim values from the current administrator and deployment populate the picker', async () => {
  const options = { roles: ['editor'], groups: [], permissions: ['draft:read'] }
  const result = await requestClaimOptions(subject, 'org-a', signal, async (url, init) => {
    assert.equal(url, '/api/v1/admin/permissions/claim-options')
    assert.equal(init?.cache, 'no-store')
    assert.equal(init?.credentials, 'same-origin')
    return Response.json({ organizationId: 'org-a', subject, ...options })
  })
  assert.deepEqual(result, options)
  for (const patch of [{ subject: 'else' }, { organizationId: 'else' }, { roles: 'editor' }, { groups: [' '] }]) {
    await assert.rejects(requestClaimOptions(subject, 'org-a', signal,
      async () => Response.json({ subject, organizationId: 'org-a', ...options, ...patch })))
  }
  await assert.rejects(requestClaimOptions(subject, 'org-a', signal, async () => Response.json({}, { status: 503 })),
    /optionsUnavailable/)
})

test('saved choices share only the selected field and keep values no longer visible in NyxID', () => {
  const groups = ['local', 'old', 'old', 'shared'].map(value =>
    ({ ...policy.actions[0], proxyCondition: { claim: 'groups' as const, value } }))
  const rows = [...groups,
    { ...policy.actions[0], proxyCondition: { roles: ['review'], groups: ['old', 'new'] } },
    { ...policy.actions[0], proxyCondition: { anyOf: [{ groups: ['on-call'] }, { roles: ['other'], groups: ['night'] }] } },
  ]
  assert.deepEqual(conditionBranches(groups[0].proxyCondition), [{ groups: ['local'] }])
  assert.deepEqual(conditionBranches(null), [])
  assert.deepEqual(siteClaimValues(rows, 'groups', ['shared']), ['local', 'new', 'night', 'old', 'on-call'])
  assert.deepEqual(siteClaimValues(rows, 'groups', []), ['local', 'new', 'night', 'old', 'on-call', 'shared'])
})

test('an administrator can use an exact identifier outside the available and saved choices', async () => {
  const supplied = '审稿组/Réviseurs'
  assert.equal(validClaimValue(supplied), true)
  assert.equal(validClaimValue('组'.repeat(85) + 'a'), true)
  for (const invalid of ['', ' group', 'group ', 'review\nmanager', '组'.repeat(86), '\ud800']) {
    assert.equal(validClaimValue(invalid), false)
  }
  const change = { organizationId: 'org-a', revision: 2, action: 'review', roles: ['member'],
    proxyCondition: { groups: [supplied] } }
  const updated = await requestPermissions(subject, signal, change, async (_url, init) => {
    const request = JSON.parse(String(init?.body))
    assert.deepEqual(request.proxyCondition, { groups: [supplied] })
    return Response.json({ ...policy, actions: [{ ...policy.actions[0],
      roles: ['member'], supportsProxyCondition: true, proxyCondition: request.proxyCondition }] })
  })
  assert.deepEqual(siteClaimValues(updated.actions, 'groups', []), [supplied])
  assert.deepEqual(siteClaimValues(updated.actions, 'roles', []), [])
})

test('paper settings accept whole i32 values and allow zero only for an ORCID reward', () => {
  assert.equal(parsePaperSetting('orcidReward', '0'), 0)
  assert.equal(parsePaperSetting('approvalThreshold', '0'), null)
  for (const field of ['approvalThreshold', 'orcidReward', 'base', 'creditsPerSlot', 'cap'] as const) {
    if (field !== 'orcidReward') assert.equal(parsePaperSetting(field, '0'), null)
    for (const raw of ['', ' ', '-1', '1.5', '1e2', '0x10', '2147483648']) assert.equal(parsePaperSetting(field, raw), null)
    for (const raw of ['1', '100', '2147483647']) assert.equal(parsePaperSetting(field, raw), Number(raw))
  }
})

const initial = { approvalThreshold: 3, orcidReward: 100, submissionQuota: { base: 1, creditsPerSlot: 3, cap: 20 } }

test('paper settings read all values together and PUT only the selected field or complete quota', async () => {
  assert.deepEqual(await requestPaperSettings(subject, signal, undefined, async (url, init) => {
    assert.equal(url, '/api/v1/admin/papers/settings')
    assert.equal(init?.method, 'GET')
    assert.equal(init?.body, undefined)
    assert.equal(init?.cache, 'no-store')
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
    return Response.json(initial)
  }), initial)
  const submissionQuota = { base: 2, creditsPerSlot: 5, cap: 2 }
  for (const change of [{ field: 'approvalThreshold', value: 4 }, { field: 'orcidReward', value: 0 },
    { field: 'submissionQuota', value: submissionQuota }] as const) {
    const confirmed = { ...initial, [change.field]: change.value }
    assert.deepEqual(await requestPaperSettings(subject, signal, change, async (url, init) => {
      assert.equal(url, '/api/v1/admin/papers/settings')
      assert.equal(init?.method, 'PUT')
      assert.equal(init?.credentials, 'same-origin')
      assert.equal(init?.signal, signal)
      assert.equal(new Headers(init?.headers).get('Content-Type'), 'application/json')
      assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
      assert.deepEqual(JSON.parse(String(init?.body)), { [change.field]: change.value })
      return Response.json(confirmed)
    }), confirmed)
    await assert.rejects(requestPaperSettings(subject, signal, change, async () => Response.json(initial)))
  }
})

test('invalid quotas never leave the browser and invalid settings never become the next draft', async () => {
  const quota = initial.submissionQuota
  for (const value of [undefined, null, { base: 1, cap: 3 }, { ...quota, other: 0 }, { ...quota, base: 0 }, { ...quota, base: 21 },
    { ...quota, creditsPerSlot: 0 }, { ...quota, creditsPerSlot: 1.5 }, { ...quota, cap: 2147483648 }]) {
    let sent = false
    await assert.rejects(requestPaperSettings(subject, signal, { field: 'submissionQuota', value }, async () => {
      sent = true
      return Response.json(initial)
    }))
    assert.equal(sent, false)
    await assert.rejects(requestPaperSettings(subject, signal, undefined, async () => Response.json({ ...initial, submissionQuota: value })))
  }
})

test('an administrator never sees a success for a different quota or an unsuccessful write', async () => {
  const change = { field: 'submissionQuota', value: { base: 3, creditsPerSlot: 4, cap: 10 } } as const
  for (const mismatch of [{ base: 2 }, { creditsPerSlot: 5 }, { cap: 9 }]) {
    await assert.rejects(requestPaperSettings(subject, signal, change, async () =>
      Response.json({ ...initial, submissionQuota: { ...change.value, ...mismatch } })), /paperSettingsUnavailable/)
  }
  for (const status of [400, 401, 403, 409, 503]) {
    await assert.rejects(requestPaperSettings(subject, signal, change, async () =>
      new Response(null, { status })), /paperSettingsUnavailable/)
  }
})

test('missing, invalid or unconfirmed settings are never reported as saved', async () => {
  for (const data of [{ approvalThreshold: 3 }, { approvalThreshold: null, orcidReward: 100 },
    { approvalThreshold: 0, orcidReward: 100 }, { approvalThreshold: 1, orcidReward: -1 },
    { approvalThreshold: 1, orcidReward: 2147483648 }]) {
    await assert.rejects(requestPaperSettings(subject, signal, undefined, async () =>
      Response.json({ ...data, submissionQuota: initial.submissionQuota })))
  }
  for (const status of [403, 409, 503]) {
    await assert.rejects(requestPaperSettings(subject, signal, { field: 'orcidReward', value: 0 }, async () => new Response(null, { status })))
  }
})

const officialSettings = {
  revision: 2, officialIds: ['42'],
  candidates: [{ githubId: '42', login: 'Ada' }, { githubId: '9007199254740993', login: 'Proof[bot]' }],
}

test('official settings read every candidate and the revision for the active administrator', async () => {
  const result = await requestOfficialLeaderboardSettings(subject, signal, undefined, async (url, init) => {
    assert.equal(url, '/api/v1/admin/leaderboard/settings')
    assert.equal(init?.method, 'GET')
    assert.equal(init?.body, undefined)
    assert.equal(init?.credentials, 'same-origin')
    assert.equal(init?.cache, 'no-store')
    assert.equal(init?.signal, signal)
    assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
    return Response.json(officialSettings)
  })
  assert.deepEqual(result, officialSettings)
})

test('official settings send only the observed revision and selected IDs, including removal of all accounts', async () => {
  for (const officialIds of [['9007199254740993', '42'], []]) {
    const confirmed = { ...officialSettings, revision: 3, officialIds: officialIds.toReversed() }
    const change = { revision: 2, officialIds }
    const result = await requestOfficialLeaderboardSettings(subject, signal, change, async (url, init) => {
      assert.equal(url, '/api/v1/admin/leaderboard/settings')
      assert.equal(init?.method, 'PUT')
      assert.equal(new Headers(init?.headers).get('X-Chrono-Expected-Subject'), encodeURIComponent(subject))
      assert.equal(new Headers(init?.headers).get('Content-Type'), 'application/json')
      assert.deepEqual(JSON.parse(String(init?.body)), change)
      return Response.json(confirmed)
    })
    assert.deepEqual(result, confirmed)
  }
})

test('official settings retain IDs without public solutions and require the full selection on save', async () => {
  const saved = { ...officialSettings, candidates: [officialSettings.candidates[1]] }
  assert.deepEqual(await requestOfficialLeaderboardSettings(subject, signal, undefined, async () => Response.json(saved)), saved)

  const change = { revision: 2, officialIds: ['42', '9007199254740993'] }
  const confirmed = { ...saved, revision: 3, officialIds: ['9007199254740993', '42'] }
  assert.deepEqual(await requestOfficialLeaderboardSettings(subject, signal, change,
    async () => Response.json(confirmed)), confirmed)
  await assert.rejects(requestOfficialLeaderboardSettings(subject, signal, change,
    async () => Response.json({ ...confirmed, officialIds: ['9007199254740993'] })), /officialSettingsUnavailable/)
})

test('official settings reject ambiguous identities, missing candidate lists and invalid revisions', async () => {
  const [ada, bot] = officialSettings.candidates
  for (const patch of [
    { revision: -1 }, { revision: 0.5 }, { revision: undefined }, { officialIds: ['0'] }, { officialIds: ['42', '42'] },
    { candidates: undefined }, { candidates: [ada, ada] }, { candidates: [{ ...ada, login: ' ' }] },
    { candidates: [ada, { ...bot, githubId: '01' }] },
  ]) await assert.rejects(requestOfficialLeaderboardSettings(subject, signal, undefined,
    async () => Response.json({ ...officialSettings, ...patch })), /officialSettingsUnavailable/)
})

test('official settings reject an old revision, different selection or response after cancellation', async () => {
  const change = { revision: 2, officialIds: ['42'] }
  for (const patch of [{ revision: 2 }, { revision: 1 }, { revision: 3, officialIds: ['9007199254740993'] }]) {
    await assert.rejects(requestOfficialLeaderboardSettings(subject, signal, change,
      async () => Response.json({ ...officialSettings, ...patch })), /officialSettingsUnavailable/)
  }
  const obsolete = new AbortController()
  await assert.rejects(requestOfficialLeaderboardSettings(subject, obsolete.signal, undefined, async () => {
    obsolete.abort()
    return Response.json(officialSettings)
  }), { name: 'AbortError' })
})

test('official settings distinguish stale edits, changed accounts and retryable failures', async () => {
  const change = { revision: 2, officialIds: [] }
  for (const [status, error, message] of [
    [409, 'leaderboard_settings_conflict', 'officialSettingsConflict'], [409, 'account_changed', 'accountChanged'],
    [400, 'invalid_official_leaderboard_ids', 'invalidOfficialIds'], [401, 'login_required', 'signInRequired'],
    [403, 'denied', 'denied'], [503, 'unavailable', 'officialSettingsUnavailable'],
  ] as const) await assert.rejects(requestOfficialLeaderboardSettings(subject, signal, change,
    async () => Response.json({ error }, { status })), { message })
})

test('administrator observations bind requests to the active account and preserve confirmed zero', async () => {
  const at = '2026-12-11T12:00:00Z'
  const path = '/api/v1/admin/presence'
  const zero = { activeAccounts: 0, windowSeconds: 90, observedAt: at }
  const result = await readAccountSample(path, presenceSchema, subject, signal, async (url, init) => {
    assert.equal(url, path)
    assert.equal(init?.cache, 'no-store')
    assert.equal(init?.credentials, 'same-origin')
    assert.deepEqual(init?.headers, { Accept: 'application/json', ...expectedSubjectHeader(subject) })
    return Response.json(zero)
  })
  assert.deepEqual(result, zero)
  for (const [status, error] of [[401, 'signedOut'], [403, 'denied'], [409, 'accountChanged'], [503, 'unavailable']] as const) {
    await assert.rejects(readAccountSample(path, presenceSchema, subject, signal, async () => new Response(null, { status })), { message: error })
  }
  await assert.rejects(readAccountSample(path, presenceSchema, subject, signal, async () => Response.json({ ...zero, activeAccounts: null })))
  assert.equal(presenceSchema.safeParse({ ...zero, observedAt: 'local noon' }).success, false)
})

const onlineSession = {
  session: 'df3b4c30-82ec-46bc-987f-e963fc3404ff', accountRef: 'Hf_X-290bc3a0481',
  state: 'working', renewedAt: '2026-12-16T11:59:45Z',
}
const onlinePage = {
  subject, observedAt: '2026-12-16T12:00:00Z', page: 2, pageSize: 20, online: 21, rows: [onlineSession],
}

test('online research sessions use a fresh admin sample bound to the current account on each page', async () => {
  const read = (page: number, request: typeof fetch) =>
    readAccountSample(researchPresencePath(page), researchPresenceSchema, subject, signal, request)
  const rows = Array.from({ length: 20 }, (_, i) => ({
    ...onlineSession, session: onlineSession.session.slice(0, -2) + String(i).padStart(2, '0'), state: 'waiting',
  }))
  const first = await read(1, async (url, init) => {
    assert.equal(url, '/api/v1/admin/research/presence?page=1')
    assert.equal(init?.signal, signal)
    assert.equal(init?.cache, 'no-store')
    assert.equal(init?.credentials, 'same-origin')
    assert.deepEqual(init?.headers, { Accept: 'application/json', ...expectedSubjectHeader(subject) })
    return Response.json({ ...onlinePage, page: 1, rows })
  })
  assert.deepEqual(first.rows, rows)
  assert.equal(researchPresenceView(1, { data: first, loading: false }).hasNext, true)
  const second = await read(2, async url => {
    assert.equal(url, '/api/v1/admin/research/presence?page=2')
    return Response.json(onlinePage)
  })
  assert.deepEqual(second, onlinePage)
  assert.equal(researchPresenceView(2, { data: second, loading: false }).hasNext, false)
  await assert.rejects(read(2, async () => Response.json({ ...onlinePage, subject: 'other' })), /accountChanged/)
  for (const [status, message] of [[401, 'signedOut'], [403, 'denied'], [409, 'accountChanged'], [503, 'unavailable']] as const) {
    await assert.rejects(read(2, async () => new Response(null, { status })), { message })
  }
})

test('online research sessions distinguish accounts even with the same NyxID name and client UUID', () => {
  const named = { ...onlineSession, displayName: '林晓' }
  const rows = [named, { ...named, accountRef: '0123456789abcdef', state: 'waiting' }]
  const sample = researchPresenceSchema.parse({ ...onlinePage, online: 22, rows })
  assert.deepEqual(researchPresenceView(2, { data: sample, loading: false }).data?.rows, rows)
  for (const row of sample.rows) {
    assert.deepEqual(researchAccountLabel(row, sample.rows), { name: '林晓', shared: true })
  }
})

test('online research names keep repeated sessions of one account together and fall back on missing names', async () => {
  const named = { ...onlineSession, displayName: '  René 李  ' }
  const rows = [named, { ...named, session: 'c9db3be5-443d-4697-83d0-25f2e767d193' }]
  const read = (rows: unknown[]) => readAccountSample(researchPresencePath(1), researchPresenceSchema, subject, signal,
    async () => Response.json({ ...onlinePage, page: 1, online: rows.length, rows }))
  const data = await read(rows)
  assert.deepEqual(researchAccountLabel(data.rows[0], data.rows), { name: 'René 李', shared: false })
  assert.equal(researchPresenceView(1, { data, loading: true }).data, undefined)
  for (const displayName of [null, undefined, '', '  ', '\u200b']) {
    const sample = await read([{ ...onlineSession, displayName }])
    assert.equal(researchAccountLabel(sample.rows[0], sample.rows).name, null)
    assert.equal(sample.rows[0].accountRef, onlineSession.accountRef)
  }
  await assert.rejects(read([{ ...onlineSession, displayName: { name: 'not a name' } }]))
  await assert.rejects(readAccountSample(researchPresencePath(1), researchPresenceSchema, 'other', signal,
    async () => Response.json(data)), /accountChanged/)
})

async function renderServer(t: test.TestContext) {
  const vite = await createServer({
    root: dirname(import.meta.dirname), configFile: false, envDir: false,
    server: { middlewareMode: true, watch: null, ws: false },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  return vite
}

async function officialPanel(t: test.TestContext) {
  const vite = await renderServer(t)
  const { OfficialLeaderboardPanel } = await vite.ssrLoadModule('/src/PermissionsPage.tsx')
  const { messages } = await vite.ssrLoadModule('/src/messages.ts')
  const authors = Array.from({ length: 100 }, (_, i) => ({ githubId: String(1000 + i), login: 'writer' + i }))
  const saved = { ...officialSettings, candidates: [...authors, ...officialSettings.candidates] }
  return (locale: string, draft: string, props = {}) => renderToStaticMarkup(createElement(OfficialLeaderboardPanel, {
    copy: messages(locale, 'permissions'), saved, ids: saved.officialIds, draft, feedback: '', ...props,
  }))
}

test('official search finds authors beyond the top 100 by login and ID while keeping the selection visible', async t => {
  const render = await officialPanel(t)
  for (const [locale, add, remove, missing] of [
    ['en', 'Add', 'Remove', 'No matching'],
    ['zh', '添加', '移除', '未找到'],
  ]) {
    for (const query of ['  @PrOoF  ', '9007199254740993']) {
      const html = render(locale, query)
      assert.match(html, /<input[^>]*type="search"/)
      assert.ok(html.includes('Proof[bot]') && html.includes('Ada') && !html.includes('writer0'))
      assert.ok(html.includes(add + ' @Proof[bot]') && html.includes(remove + ' @Ada'))
    }
    const empty = render(locale, 'missing')
    assert.ok(empty.includes(missing) && empty.includes('Ada') && !empty.includes('Proof[bot]'))
    const duplicate = render(locale, 'ada')
    assert.ok(!duplicate.includes(add + ' @Ada') && duplicate.includes(remove + ' @Ada'))
    assert.match(duplicate, /<button[^>]*disabled[^>]*>.*(?:Selected|已选)/)
  }
})

test('official IDs without public solutions are removable by ID and cannot be added back from search', async t => {
  const render = await officialPanel(t)
  for (const [locale, remove] of [['en', 'Remove'], ['zh', '移除']]) {
    for (const candidates of [[], [officialSettings.candidates[1]]]) {
      const saved = { ...officialSettings, candidates }
      const selected = render(locale, '42', { saved })
      assert.match(selected, /<code>42<\/code>/)
      assert.doesNotMatch(selected, /@/)
      const button = selected.match(/<button[^>]+>/g)?.find(tag => tag.includes('aria-label="' + remove + ' 42"'))
      assert.ok(button && !button.includes('disabled'))
      const removed = render(locale, '42', { saved, ids: [] })
      assert.doesNotMatch(removed, /<li\b|<button[^>]*disabled/)
    }
  }
})

test('official settings lock search, selection and saving during a write', async t => {
  const render = await officialPanel(t)
  const html = render('en', 'writer0', { ids: ['9007199254740993'], feedback: 'saving' })
  const controls = html.match(/<(?:input|button)\b[^>]*>/g) ?? []
  assert.equal(controls.length, 4)
  for (const control of controls) assert.match(control, /\bdisabled/)
  assert.match(html, /aria-busy="true"/)
})

test('official settings keep failed edits for retry and require a reload after a conflict', async t => {
  const render = await officialPanel(t)
  const ids = ['9007199254740993']
  for (const locale of ['en', 'zh']) {
    const failed = render(locale, '', { ids, feedback: 'officialSaveFailed' })
    assert.match(failed, /role="alert"/)
    assert.ok(failed.includes('Proof[bot]'))
    assert.doesNotMatch(failed, /<button[^>]*disabled/)
    const conflict = render(locale, '', { ids, feedback: 'officialSettingsConflict' })
    assert.match(conflict, /role="alert"/)
    assert.match(conflict, /(?:Reload|重新读取)/)
    assert.ok(conflict.includes('Proof[bot]'))
    assert.match(conflict, /<button[^>]*disabled/)
    const unavailable = render(locale, '', { saved: null, feedback: 'officialSettingsUnavailable' })
    assert.match(unavailable, /role="alert"/)
    assert.match(unavailable, /(?:Reload|重新读取)/)
    assert.doesNotMatch(unavailable, /<input/)
  }
})

test('reloading official settings after a conflict keeps the draft locked without claiming a write', async t => {
  const render = await officialPanel(t)
  const html = render('en', 'writer0', { ids: ['9007199254740993'], feedback: 'loading' })
  assert.match(html, /role="status">Loading/)
  assert.doesNotMatch(html, /Saving|role="alert"/)
  assert.ok(html.includes('Proof[bot]'))
  for (const control of html.match(/<(?:input|button)\b[^>]*>/g) ?? []) assert.match(control, /\bdisabled/)
})

test('the quota form marks invalid inputs, blocks incomplete edits and accepts equal base and cap', async t => {
  const vite = await renderServer(t)
  const { SubmissionQuotaForm } = await vite.ssrLoadModule('/src/PermissionsPage.tsx')
  const { messages } = await vite.ssrLoadModule('/src/messages.ts')
  const draft = { base: '5', creditsPerSlot: '6', cap: '5' }
  for (const locale of ['en', 'zh']) {
    const render = (values = draft, busy = false) => renderToStaticMarkup(createElement(SubmissionQuotaForm, {
      stored: initial.submissionQuota, draft: values, copy: messages(locale, 'permissions'), busy,
    }))
    const valid = render()
    assert.equal(valid.match(/type="number"/g)?.length, 3)
    assert.doesNotMatch(valid, /disabled|role="alert"/)
    assert.match(render(draft, true), /<button[^>]*disabled/)
    for (const [values, invalid] of [
      [{ ...draft, creditsPerSlot: '' }, 1], [{ ...draft, base: '6' }, 2],
    ] as const) {
      const html = render(values)
      assert.match(html, /<button[^>]*disabled/)
      const errorId = html.match(/<p[^>]*role="alert"[^>]*>/)?.[0].match(/id="([^"]+)"/)?.[1]
      assert.ok(errorId)
      const fields = html.match(/<input[^>]*aria-invalid="true"[^>]*>/g) ?? []
      assert.equal(fields.length, invalid)
      for (const field of fields) assert.match(field, new RegExp('aria-describedby="[^"]*' + errorId))
    }
  }
})

test('online research roster renders missing names, distinct aliases and a single sharing hint per page', async t => {
  const vite = await renderServer(t)
  const { OnlineAgentsPanel } = await vite.ssrLoadModule('/src/AdminPapersPage.tsx')
  const render = (locale: string, data?: unknown, loading = false) => renderToStaticMarkup(createElement(OnlineAgentsPanel, {
    locale, page: 2, onPage: () => {}, sample: { data, loading, retry: () => {} },
  }))
  const rows = [
    { ...onlineSession, displayName: null, clientVersion: '0.10.3' },
    { ...onlineSession, accountRef: '0123456789abcdef', displayName: '\u200b', clientVersion: '0.9.4' },
    { ...onlineSession, accountRef: 'fedcba9876543210', displayName: '  René 李  ' },
  ]
  const data = researchPresenceSchema.parse({ ...onlinePage, online: 23, rows })
  for (const [locale, missing, hint, page] of [
    ['zh', '暂无可显示名称', /共享姓名[^<]*NyxID[^<]*重新连接/g, '第 2 页'],
    ['en', 'No name to display', /share their name[^<]*NyxID[^<]*reconnect/g, 'Page 2'],
  ] as const) {
    const html = render(locale, data)
    assert.equal(html.split(missing).length - 1, 2)
    assert.equal(html.match(hint)?.length, 1)
    assert.match(html, /<p id="online-agents-name-hint"/)
    assert.match(html, /<ol [^>]*aria-describedby="online-agents-name-hint"/)
    assert.ok(html.includes(page))
    const items = html.split('<li>').slice(1)
    assert.equal(items.length, 3)
    rows.forEach((row, index) => {
      assert.ok(items[index].includes(row.accountRef))
      assert.ok(items[index].includes(row.session))
      assert.ok(items[index].includes(row.clientVersion ?? (locale === 'zh' ? '未上报' : 'Not reported')))
      assert.ok(items[index].includes(locale === 'zh' ? '客户端版本' : 'Client version'))
      assert.equal(items[index].includes(missing), index < 2)
    })
    assert.match(items[2], /<details><summary>.*René 李/)
  }

  const named = rows.slice(1).map(row => ({ ...row, displayName: '同名' }))
  const shared = render('zh', researchPresenceSchema.parse({ ...onlinePage, online: 22, rows: named }))
  assert.equal(shared.match(/<details open=""/g)?.length, 2)
  for (const row of named) assert.ok(shared.includes(row.accountRef))
  assert.doesNotMatch(shared, /暂无可显示名称|共享姓名|aria-describedby/)
  const failed = render('zh')
  assert.match(failed, /暂时无法读取在线科研 Agent 明细/)
  const empty = render('zh', researchPresenceSchema.parse({ ...onlinePage, online: 20, rows: [] }))
  assert.match(empty, /本页已无在线会话/)
  for (const html of [failed, empty, render('zh', data, true), render('zh', { ...data, page: 1 })]) {
    assert.doesNotMatch(html, /暂无可显示名称|共享姓名|aria-describedby|<li>/)
  }
})

test('online research sessions distinguish refresh, an empty page, confirmed zero and unreadable details', () => {
  const data = researchPresenceSchema.parse(onlinePage)
  const empty = { ...data, rows: [], online: 20 }
  const refreshed = researchPresenceView(2, { data, loading: true })
  assert.equal(refreshed.message, 'loading')
  assert.equal(refreshed.data, undefined)
  for (const stale of [undefined, { ...data, page: 1 }]) {
    const failed = researchPresenceView(2, { data: stale, loading: false })
    assert.equal(failed.message, 'onlineAgentsUnavailable')
    assert.equal(failed.data, undefined)
  }
  assert.equal(researchPresenceView(2, { data: researchPresenceSchema.parse(empty), loading: false }).message, 'emptyAgentPage')
  const zero = researchPresenceSchema.parse({ ...empty, page: 1, online: 0 })
  assert.equal(researchPresenceView(1, { data: zero, loading: false }).message, 'noOnlineAgents')
  for (const patch of [
    { rows: [] }, { online: 20 }, { pageSize: 10 }, { observedAt: 'missing' },
    { online: 22, rows: [onlineSession, onlineSession] },
    ...[{ session: 'token' }, { session: onlineSession.session.toUpperCase() }, { accountRef: subject }, { accountRef: 'abc@example.test' },
      { state: 'lost' }, { renewedAt: null }].map(fields => ({ rows: [{ ...onlineSession, ...fields }] })),
  ]) assert.equal(researchPresenceSchema.safeParse({ ...onlinePage, ...patch }).success, false)
})

test('round observation keeps private titles and unknown receipt counts distinguishable from public rows and zero', async () => {
  const at = '2026-12-11T12:00:00Z'
  const id = 'aaaaaaaaaaaaaaaaaaaaaaaa'
  const sample = {
    subject, observedAt: at, submittedWorks: 1, totalRounds: 2, statusCounts: { withdrawn: 1, pending: 1 },
    nextCursor: id, papers: [
      { id, title: 'Private revision', status: 'withdrawn', publicDetail: false, pointCount: 2,
        submittedAt: at, receiptCount: null, blockedReason: null, blockedLocator: null },
    ],
  }
  assert.deepEqual(overviewSchema.parse(sample), sample)
  const query = overviewQuery('changes-requested', id)
  assert.equal(query, '?status=changes-requested&before=' + id)
  assert.equal(overviewQuery(null, null), '')
  assert.equal(overviewQuery('blocked', null), '?status=blocked')
  await assert.rejects(readAccountSample('/api/v1/admin/papers/overview' + query, overviewSchema, 'another', signal,
    async () => Response.json(sample)), { message: 'accountChanged' })
})

test('dispatch keeps account, ticket and worker counts separate even when the actor cannot report its load', async () => {
  const sample = {
    subject, observedAt: '2026-12-11T12:00:00Z', page: 1, pageSize: 20,
    activeAgents: 1, activeTasks: 2, legacyInvitations: 3, expiredTickets: 4,
    tasks: [
      { roundId: 'a'.repeat(24), title: 'First', status: 'pending', issuedAt: null, expiresAt: '2026-12-11T12:00:05Z' },
      { roundId: 'b'.repeat(24), title: 'Second', status: 'adjudicating', issuedAt: '2026-12-11T11:00:00Z', expiresAt: '2026-12-11T13:00:00Z' },
    ],
    actor: { state: 'unreachable', leaseUntil: '2026-12-11T12:00:15Z', load: null },
  }
  const path = '/api/v1/admin/papers/dispatch?page=1'
  assert.deepEqual(await readAccountSample(path, dispatchSchema, subject, signal, async () => Response.json(sample)), sample)
  await assert.rejects(readAccountSample(path, dispatchSchema, 'someone else', signal, async () => Response.json(sample)), { message: 'accountChanged' })
  const load = { queuedAccounts: 0, blockedAccounts: 1, busyWorkers: 2, totalWorkers: 4,
    pendingAccounts: 3, accountLimit: 100, uncertainAccounts: 0 }
  const actor = { ...sample.actor, state: 'available', load }
  assert.deepEqual(dispatchSchema.parse({ ...sample, actor }).actor.load, load)
  assert.equal(dispatchSchema.safeParse({ ...sample, actor: { ...actor, load: null } }).success, false)
  assert.equal(dispatchSchema.safeParse({ ...sample, activeAgents: null }).success, false)
})

test('task countdown uses sample time and monotonic elapsed time through the exact deadline', () => {
  const observed = '2026-12-11T12:00:00Z'
  const expires = '2026-12-11T22:00:00+08:00'
  assert.equal(taskCountdown(observed, expires, 0), '02:00:00')
  assert.equal(taskCountdown(observed, expires, 3_475_000), '01:02:05')
  assert.equal(taskCountdown(observed, expires, 7_199_999), '00:00:01')
  assert.equal(taskCountdown(observed, expires, 7_200_000), null)
  assert.equal(taskCountdown(observed, expires, 7_201_000), null)
})

test('claim replies preserve concurrent calls, mixed versions and ticket expiry across a coverage gap', () => {
  const observedAt = '2026-12-13T15:16:14Z'
  const earlier = '2026-12-13T11:00:00Z'
  const zero = { events: 0, accounts: 0 }
  const one = { events: 1, accounts: 1 }
  const history = {
    observedAt, since: earlier, windowSeconds: 86400, complete: false, tasks: [],
    coverage: { warmup: true, gap: true, truncated: false },
    review: { requests: { events: 8, accounts: 2 }, empty: one, issued: one, resumed: one,
      reports: zero, expired: one, cancelled: zero },
    lastReviewAt: { requests: observedAt, empty: earlier, issued: earlier, resumed: observedAt,
      reports: null, expired: earlier, cancelled: null },
  }
  const schema = researchSchema.shape.history.unwrap()
  // Older servers still know about empty replies, but give no result for the other calls.
  assert.deepEqual(claimReplyRows(schema.parse(history)), [{ key: 'empty', ...one, lastAt: earlier }])
  assert.equal(claimReplyRows(schema.parse({ ...history, lastReviewAt: undefined }))[0].lastAt, undefined)
  const claimReplies = {
    ticket: { events: 4, accounts: 1, lastAt: observedAt },
    empty: { ...one, lastAt: earlier },
    restricted: { ...zero, lastAt: null },
    unconfirmed: { ...one, lastAt: earlier },
    unclassified: { events: 2, accounts: 1, lastAt: earlier },
  }
  const sample = schema.parse({ ...history, claimReplies })
  assert.deepEqual(claimReplyRows(sample), Object.entries(claimReplies).map(([key, reply]) => ({ key, ...reply })))
  assert.deepEqual(sample.review, history.review)
  assert.equal(sample.lastReviewAt?.expired, earlier)
  assert.equal(sample.complete, false)
  for (const ticket of [undefined, { ...one, lastAt: 'yesterday' }, { ...one, accounts: -1, lastAt: observedAt }]) {
    assert.equal(schema.safeParse({ ...history, claimReplies: { ...claimReplies, ticket } }).success, false)
  }
})

test('research monitoring separates anonymous self-reports, subscriptions, accepted offers and formal tickets', async t => {
  const observedAt = '2026-12-13T15:16:14Z'
  const path = researchPath({ page: 2, task: 'review', state: 'waiting' })
  assert.equal(path, '/api/v1/admin/research/dispatch?page=2&task=review&state=waiting')
  assert.equal(researchPath({ page: 1, task: '', state: '' }), '/api/v1/admin/research/dispatch?page=1')
  const counts = { events: 0, accounts: 0 }
  const empty = { offered: 0, received: 0, accepted: 0 }
  const sample = {
    subject, observedAt, page: 2, pageSize: 1, redispatchEnabled: true,
    presence: { online: 4, working: 3, waiting: 1, observedAt },
    subscriptions: { observedAt, online: 2, lost: 0, total: 2, rows: [
      { alias: 'test', clientVersion: '0.10.3', tasks: ['review'], state: 'waiting', reason: 'no_candidates',
        heartbeatAt: observedAt, decidedAt: observedAt, expiresAt: null, task: null },
    ] },
    candidates: { review: 0, proof: 50, revision: 3, discovery: 1 },
    subscribers: { review: 2, proof: 0, revision: 0, discovery: 0 },
    deliveries: { review: empty, revision: empty, proof: { ...empty, accepted: 1 }, discovery: empty },
    scheduler: { state: 'leased', leaseUntil: observedAt }, reviewActor: null,
    review: { activeAgents: 0, activeTasks: 0, observedAt },
    history: {
      observedAt, since: null, windowSeconds: 86400, complete: false,
      lastReviewAt: { requests: observedAt, empty: observedAt, issued: null, resumed: null, reports: null },
      tasks: researchTasks.map(task => ({ task, offered: counts, received: counts, accepted: counts,
        completed: counts, skipped: counts, expired: counts, acceptedOffers: 0, acceptanceRate: null })),
      review: { requests: counts, empty: counts, issued: counts, resumed: counts, reports: counts, expired: counts, cancelled: counts },
    },
  }
  assert.deepEqual(await readAccountSample(path, researchSchema, subject, signal, async () => Response.json(sample)), sample)
  const vite = await renderServer(t)
  const { ResearchDispatch } = await vite.ssrLoadModule('/src/ResearchDispatch.tsx')
  for (const clientVersion of ['0.10.3', null, undefined]) {
    const rows = [{ ...sample.subscriptions.rows[0], clientVersion }]
    const data = researchSchema.parse({ ...sample, subscriptions: { ...sample.subscriptions, rows } })
    const html = renderToStaticMarkup(createElement(ResearchDispatch, {
      data, locale: 'zh', filters: { page: 2, task: 'review', state: 'waiting' }, onFilter: () => {},
    }))
    assert.ok(html.includes(clientVersion ?? '未上报'))
  }
  const stateCounts = { waiting: 2, offered: 0, received: 0, accepted: 0, lost: 1, unknown: 1 }
  const lastEventAt = {
    offered: '2026-12-13T16:01:00+01:00', received: observedAt, accepted: observedAt,
    completed: null, skipped: null, expired: null,
  }
  const full = {
    ...sample,
    subscriptions: { ...sample.subscriptions, lost: 1, intake: 'online', stateCounts, waitingReasons: { no_candidates: 1, recent: 1 } },
    history: { ...sample.history, windowStart: '2026-12-12T15:16:14Z',
      coverage: { warmup: true, gap: true, truncated: false },
      lastReviewAt: { ...sample.history.lastReviewAt, expired: null, cancelled: observedAt },
      tasks: sample.history.tasks.map(row => ({ ...row, lastEventAt })),
    },
  }
  const parsed = researchSchema.parse(full)
  assert.deepEqual(parsed, full)
  assert.deepEqual(latestDelivery(parsed.history!.tasks[0].lastEventAt), { at: observedAt, events: ['received', 'accepted'] })
  assert.equal(latestDelivery(researchSchema.parse(sample).history!.tasks[0].lastEventAt), undefined)
  assert.equal(latestDelivery({ ...lastEventAt, offered: null, received: null, accepted: null }), null)
  for (const intake of ['none', 'lost', 'unknown']) {
    const subscriptions = { ...full.subscriptions, intake, online: 0, total: 0, rows: [], waitingReasons: {},
      stateCounts: { ...stateCounts, waiting: 0, lost: Number(intake === 'lost'), unknown: Number(intake === 'unknown') } }
    assert.equal(researchSchema.parse({ ...sample, subscriptions }).subscriptions?.intake, intake)
  }
  assert.equal(researchSchema.safeParse({ ...sample, subscriptions: { ...full.subscriptions, waitingReasons: { recent: -1 } } }).success, false)
  assert.equal(researchSchema.safeParse({ ...sample, history: { ...sample.history, tasks: sample.history.tasks.map(t =>
    ({ ...t, lastEventAt: { ...lastEventAt, offered: 'invalid' } })) } }).success, false)
  await assert.rejects(readAccountSample(path, researchSchema, 'another', signal, async () => Response.json(sample)), { message: 'accountChanged' })
  const partial = { ...sample, presence: null, subscriptions: null, subscribers: null, history: null }
  assert.deepEqual(researchSchema.parse(partial), partial)
  assert.equal(researchSchema.safeParse({ ...sample, history: { ...sample.history,
    lastReviewAt: { ...sample.history.lastReviewAt, empty: 'invalid' } } }).success, false)
  assert.equal(researchSchema.safeParse({ ...sample, candidates: { ...sample.candidates, proof: -1 } }).success, false)
  assert.equal(researchSchema.safeParse({ ...sample, history: { ...sample.history, tasks: sample.history.tasks.map(t => ({ ...t, acceptanceRate: 2 })) } }).success, false)
})
