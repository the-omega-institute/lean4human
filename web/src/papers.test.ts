import test from 'node:test'
import assert from 'node:assert/strict'
import { paperRequest, hasPublicProblem, ownerActions, paperHistoryDays, paperProgress, paperStages, roundProblemItems, type Paper, type PlanResult } from './papers.ts'

const paper: Paper = {
  id: 'frozen-round', title: 'An example', status: 'changes-requested', pointCount: 1, isOwner: true,
  sourceSha256: 'e'.repeat(64), sourceUrl: 'https://example.org/v1', points: [],
}

test('owner actions follow round state while public visitors only read the plan and outcomes', () => {
  assert.deepEqual(ownerActions({ ...paper, status: 'pending' }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions({ ...paper, status: 'verified' }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions({ ...paper, status: 'verified', canWithdraw: false }), { withdraw: false, revise: false })
  assert.deepEqual(ownerActions({ ...paper, status: 'verified', canWithdraw: true }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions(paper), { withdraw: false, revise: true })
  assert.deepEqual(ownerActions({ ...paper, status: 'blocked' }), { withdraw: false, revise: true })
  for (const status of ['materializing', 'completed']) {
    assert.deepEqual(ownerActions({ ...paper, status }), { withdraw: false, revise: false })
  }
  for (const status of ['pending', 'verified', 'changes-requested', 'returned', 'withdrawn', 'blocked']) {
    assert.deepEqual(ownerActions({ ...paper, status, isOwner: false }), { withdraw: false, revise: false })
  }
})

test('paper progress reports the current phase for primary and branching round states', () => {
  assert.deepEqual(paperStages, ['review', 'execute', 'complete'])
  const cases = [
    ['pending', 'review', 'active'],
    ['adjudicating', 'review', 'attention'],
    ['changes-requested', 'review', 'attention'],
    ['verified', 'execute', 'active'],
    ['materializing', 'execute', 'active'],
    ['blocked', 'execute', 'attention'],
    ['completed', 'complete', 'success'],
    ['returned', null, 'attention'],
    ['withdrawn', null, 'neutral'],
    ['superseded', null, 'neutral'],
    ['accepted', null, 'neutral'],
  ] as const
  for (const [status, stage, tone] of cases) {
    assert.deepEqual(paperProgress(status), { status, stage, tone })
  }
})

test('new or unrecognized state codes cannot supply a phase or enable owner actions', () => {
  for (const status of ['in-review', '', '__proto__', 'constructor', 'toString']) {
    assert.deepEqual(paperProgress(status), { status: 'unknown', stage: null, tone: 'neutral' })
    assert.deepEqual(ownerActions({ ...paper, status }), { withdraw: false, revise: false })
  }
  assert.deepEqual(ownerActions({ ...paper, status: 'accepted' }), { withdraw: false, revise: false })
})

test('the history groups instants by UTC day and keeps untimed reports out of the chronology', () => {
  const history = {
    submittedAt: '2026-12-02T00:30:00+08:00',
    milestones: [
      { status: 'completed', at: '2026-12-02T16:00:00Z' },
      { status: 'verified', at: '2026-12-02T12:00:00Z' },
    ],
    review: { supports: 3, objections: 1, days: [
      { date: '2026-12-02', supports: 2, objections: 0 },
      { date: '2026-12-01', supports: 0, objections: 1 },
    ] },
  }
  const { days, undated } = paperHistoryDays(history)
  assert.deepEqual(days.map(day => day.date), ['2026-12-01', '2026-12-02'])
  assert.deepEqual(days[0].events, [{ status: 'submitted', at: history.submittedAt }])
  assert.deepEqual(days[1].events.map(event => event.status), ['verified', 'completed'])
  assert.deepEqual(days.map(day => day.review), [{ supports: 0, objections: 1 }, { supports: 2, objections: 0 }])
  assert.equal(undated, 1)
  const early = paperHistoryDays({ submittedAt: history.submittedAt, milestones: [], review: null })
  assert.equal(early.days.length, 1)
  assert.equal(early.days[0].review, undefined)
})

test('only site problem receipts from this round appear in inventory order, including partial execution', () => {
  const points = ['proposed', 'reuse', 'external', 'new', 'derived', 'uncertain'].map(locator => ({ locator }))
  const receipts: PlanResult[] = [
    { locator: 'new', kind: 'create', problemId: 'E6ED', publicationStage: 'queued' },
    { locator: 'external', kind: 'external', target: 'https://example.org/work' },
    { locator: 'reuse', kind: 'local', problemId: '48E4' },
    { locator: 'derived', kind: 'derived', target: 'new' },
    { locator: 'uncertain', kind: 'uncertain' },
  ]
  const results = new Map(receipts.map(receipt => [receipt.locator, receipt]))
  assert.deepEqual(roundProblemItems(points, results), [
    { number: 2, result: receipts[2] }, { number: 4, result: receipts[0] },
  ])
  assert.deepEqual(roundProblemItems(points, new Map()), [])
})

test('a new problem ID becomes a public link only with a ready receipt', () => {
  for (const publicationStage of [undefined, 'queued', 'provisioning', 'failed', 'deleted', 'future']) {
    assert.equal(hasPublicProblem({ locator: 'item', kind: 'create', problemId: 'E6ED', publicationStage }), false)
  }
  assert.equal(hasPublicProblem({ locator: 'item', kind: 'create', problemId: 'E6ED', publicationStage: 'ready' }), true)
  assert.equal(hasPublicProblem({ locator: 'item', kind: 'local', problemId: '48E4' }), true)
  assert.equal(hasPublicProblem({ locator: 'item', kind: 'create', publicationStage: 'ready' }), false)
})

test('public paper reads omit account credentials while private reads bind the current subject', async t => {
  const requests: RequestInit[] = []
  t.mock.method(globalThis, 'fetch', async (_path: string, options: RequestInit) => {
    requests.push(options)
    return Response.json({})
  })
  await paperRequest('/api/v1/papers', null)
  await paperRequest('/api/v1/account/papers', 'member')
  assert.deepEqual(requests.map(request => request.credentials), ['omit', 'same-origin'])
  assert.equal(new Headers(requests[0].headers).has('x-chrono-expected-subject'), false)
  assert.equal(new Headers(requests[1].headers).get('x-chrono-expected-subject'), 'member')
})
