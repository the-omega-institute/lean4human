import assert from 'node:assert/strict'
import test from 'node:test'
import { readContributorProfile, type PublicContributorProfile } from './contributors.ts'

const githubId = '1593871'
const problemId = 'L4H-20261209-120000-ABCD-Published'
const repository = 'https://github.com/example/published'
const proofSha = 'b'.repeat(40)
const verifiedAt = '2026-12-09T05:00:00Z'
const nextBefore = '1796792400000:' + problemId
const profile: PublicContributorProfile = {
  githubId,
  login: 'ada',
  summary: { acceptedSolutions: 3, formalizations: 1, openResolutions: 1, uncategorized: 1, proved: 2, disproved: 1 },
  works: [{
    problemId, title: '中文题名', status: 'proved', category: 'formalization', publishedAt: '2026-12-08T05:00:00.000Z',
    literature: {
      roles: ['written-proof'], origin: { proposers: ['Ada'], sourceYear: 1832, referenceIndex: 0 },
      contribution: { kind: 'formalized-proof', explanation: '形式化了原证明', proofSha, referenceIndex: 0 },
    },
    inscription: {
      verdict: 'proved', proofSha, commitUrl: repository + '/commit/' + proofSha, verifiedAt,
      runId: '44', runAttempt: 2, runUrl: repository + '/actions/runs/44/attempts/2',
      pullRequestNumber: '42', pullRequestUrl: repository + '/pull/42',
      pullRequestCreatedAt: '2026-12-09T04:00:00Z', author: { githubId, login: 'ada' },
    },
  }],
  nextBefore,
}

test('a contributor page reads anonymous localized works and preserves the pagination cursor', async t => {
  const signal = new AbortController().signal
  const lastPage = { githubId, login: profile.login, summary: profile.summary, works: [] }
  const responses = [profile, lastPage]
  const request = t.mock.method(globalThis, 'fetch', async (_input: RequestInfo | URL, _init?: RequestInit) => {
    return Response.json(responses.shift())
  })
  assert.deepEqual(await readContributorProfile(githubId, { locale: 'zh', signal }), { status: 'ok', profile })
  assert.deepEqual(await readContributorProfile(githubId, { locale: 'zh', before: nextBefore, limit: 1, signal }),
    { status: 'ok', profile: lastPage })
  assert.deepEqual(request.mock.calls.map(call => call.arguments[0]), [
    '/api/v1/contributors/' + githubId + '?locale=zh',
    '/api/v1/contributors/' + githubId + '?locale=zh&before=1796792400000%3A' + problemId + '&limit=1',
  ])
  for (const { arguments: [, init] } of request.mock.calls) {
    assert.equal(init?.credentials, 'omit')
    assert.equal(init?.signal, signal)
    const headers = new Headers(init?.headers)
    assert.equal(headers.get('Accept'), 'application/json')
    assert.equal(headers.has('Authorization'), false)
    assert.equal(headers.has('X-Chrono-Expected-Subject'), false)
  }
})

test('HTTP failures distinguish invalid, missing, and unavailable profiles', async t => {
  const statuses = [400, 404, 503]
  const request = t.mock.method(globalThis, 'fetch', async (_input: RequestInfo | URL) => {
    return new Response(null, { status: statuses.shift() })
  })
  assert.deepEqual(await readContributorProfile('bad/id'), { status: 'invalid' })
  assert.equal(request.mock.calls[0].arguments[0], '/api/v1/contributors/bad%2Fid')
  assert.deepEqual(await readContributorProfile(githubId), { status: 'not_found' })
  assert.deepEqual(await readContributorProfile(githubId), { status: 'error' })
})

test('malformed profiles including invalid evidence never reach the reader', async t => {
  const work = profile.works[0]
  const invalid = [
    { ...profile, githubId: '42' },
    { ...profile, summary: { ...profile.summary, acceptedSolutions: 7 } },
    { ...profile, nextBefore: 123 },
    { ...profile, works: [{ ...work, inscription: undefined }] },
    { ...profile, works: [{ ...work, status: 'disproved' }] },
    { ...profile, works: [{ ...work, literature: { roles: ['unrecognized'] } }] },
    { ...profile, works: [{ ...work, inscription: { ...work.inscription, commitUrl: 'https://example.test/proof' } }] },
  ]
  const responses = [new Response('{'), ...invalid.map(value => Response.json(value))]
  t.mock.method(globalThis, 'fetch', async () => {
    const response = responses.shift()
    if (!response) throw new TypeError('offline')
    return response
  })
  for (const value of ['malformed JSON', ...invalid, 'network error']) {
    assert.deepEqual(await readContributorProfile(githubId), { status: 'error' }, JSON.stringify(value))
  }
})
