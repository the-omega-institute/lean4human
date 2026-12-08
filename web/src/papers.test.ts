import test from 'node:test'
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { editPoint, inventoryPayload, ownerActions, reviewTemplates, type EditablePoint, type Paper } from './papers.ts'

function metadata() {
  const values = new FormData()
  values.set('paperIdentity', 'https://doi.org/10.1234/example')
  values.set('url', 'https://example.org/edition-1.pdf')
  values.set('title', 'An example')
  return values
}

const paper: Paper = {
  id: 'frozen-round', title: 'An example', status: 'changes-requested', pointCount: 1, isOwner: true,
  sourceSha256: 'e'.repeat(64), sourceUrl: 'https://example.org/v1', points: [],
}

test('submit the full recorded inventory including reused, derived and uncertain items in source order', async () => {
  const form = metadata()
  form.set('file', new File(['version 1'], 'paper.pdf'))
  const base = { locator: 'Theorem', statement: 'P', quote: 'P', form: 'conjecture' as const }
  const evidence = { reason: 'Does not follow because…', searchEvidence: 'Checked theorem A…' }
  const points: EditablePoint[] = [
    { ...base, disposition: { kind: 'create', ...evidence, target: 'obsolete', publicationText: JSON.stringify({ leanStatement: 'True' }), proposalText: JSON.stringify({ clauses: [1] }) } },
    { ...base, locator: 'Question', disposition: { kind: 'local', ...evidence, target: 'problem-1' } },
    { ...base, locator: 'Appendix A', disposition: { kind: 'external', ...evidence, target: 'https://example.org/theorem' } },
    { ...base, locator: 'Corollary', disposition: { kind: 'derived', ...evidence, target: 'Theorem' } },
    { ...base, locator: 'Appendix B', disposition: { kind: 'uncertain', ...evidence } },
  ]
  const payload = await inventoryPayload(form, points)
  assert.equal(payload.paperIdentity, form.get('paperIdentity'))
  assert.equal(payload.sourceSha256, createHash('sha256').update('version 1').digest('hex'))
  assert.deepEqual(payload.points.map(p => p.locator), points.map(p => p.locator))
  assert.deepEqual(payload.points.map(p => p.disposition.target), [undefined, 'problem-1', 'https://example.org/theorem', 'Theorem', undefined])
  assert.deepEqual(payload.points[0].disposition.publication, { leanStatement: 'True' })
  assert.deepEqual(payload.points[0].disposition.proposal, { clauses: [1] })
  assert.equal('supersedes' in payload, false)
})

test('corrections reuse the frozen edition, preserve the source, and bind to the superseded round', async () => {
  const old = { locator: 'Q1', form: 'open-question' as const, quote: 'Q?', statement: 'Q?' }
  const point = editPoint(old)
  assert.equal(point.disposition.kind, '')
  await assert.rejects(inventoryPayload(metadata(), [point], paper), /invalid_paper_inventory/)
  point.disposition = { kind: 'local', reason: 'Equivalent after specializing n=3', searchEvidence: 'Checked the published target' }
  await assert.rejects(inventoryPayload(metadata(), [point], paper), /invalid_paper_inventory/)
  point.disposition.target = 'problem-42'
  const payload = await inventoryPayload(metadata(), [point], paper)
  assert.equal(payload.sourceSha256, paper.sourceSha256)
  assert.equal(payload.supersedes, paper.id)
  assert.deepEqual(payload.points[0], { ...old, disposition: point.disposition })
  assert.equal('disposition' in old, false)
})

test('owner actions follow round state while public visitors only read the plan and outcomes', () => {
  assert.deepEqual(ownerActions({ ...paper, status: 'pending' }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions({ ...paper, status: 'verified' }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions(paper), { withdraw: false, revise: true })
  assert.deepEqual(ownerActions({ ...paper, status: 'blocked' }), { withdraw: false, revise: true })
  for (const status of ['materializing', 'completed']) {
    assert.deepEqual(ownerActions({ ...paper, status }), { withdraw: false, revise: false })
  }
  for (const status of ['pending', 'verified', 'changes-requested', 'returned', 'withdrawn', 'blocked']) {
    assert.deepEqual(ownerActions({ ...paper, status, isOwner: false }), { withdraw: false, revise: false })
  }
})

test('a blocked plan can link its already published result when the owner corrects the remaining items', async () => {
  const blocked: Paper = { ...paper, status: 'blocked', blockedLocator: 'Corollary 2', points: [
    { locator: 'Theorem 1', form: 'proved-in-source', quote: 'P', statement: 'P',
      disposition: { kind: 'create', reason: 'Independent theorem', searchEvidence: 'No previous target', publication: {}, proposal: {} } },
    { locator: 'Corollary 2', form: 'proved-in-source', quote: 'Q', statement: 'Q',
      disposition: { kind: 'derived', reason: 'Apply Theorem 1', searchEvidence: 'Checked the hypotheses', target: 'Theorem 1' } },
  ], planResults: [{ locator: 'Theorem 1', kind: 'create', problemId: 'problem-42', publicationStage: 'ready' }] }
  assert.equal(ownerActions(blocked).revise, true)
  const points = blocked.points.map(editPoint)
  points[0].disposition = { kind: 'local', target: blocked.planResults![0].problemId, reason: 'Same published target', searchEvidence: 'Verified the public problem' }
  const payload = await inventoryPayload(metadata(), points, blocked)
  assert.equal(payload.supersedes, blocked.id)
  assert.equal(payload.sourceSha256, blocked.sourceSha256)
  assert.equal(payload.points[0].disposition.kind, 'local')
  assert.equal(payload.points[0].disposition.target, 'problem-42')
  assert.equal('planResults' in payload, false)
  assert.equal(blocked.planResults![0].kind, 'create')
})

test('an edited new problem retains the exact source-review package and rejects unparsable objects', async () => {
  const disposition = { kind: 'create' as const, reason: 'Independent target', searchEvidence: 'Checked prior publications',
    publication: { leanStatement: '∀ n : Nat, n + 0 = n' }, proposal: { reading: { en: { credit: 'Original author' } } } }
  const reviewMaterial = { manuscript: 'Source', lean: 'Lean file', sourceDigest: '1'.repeat(64), targetDigest: '2'.repeat(64) }
  const editable = editPoint({ locator: 'Thm 2', statement: 'P', quote: 'P', form: 'proved-in-source', disposition, reviewMaterial })
  const payload = await inventoryPayload(metadata(), [editable], paper)
  assert.deepEqual(payload.points[0].disposition, disposition)
  assert.equal('reviewMaterial' in payload.points[0], false)
  for (const bad of ['', '[]', '{']) {
    await assert.rejects(inventoryPayload(metadata(), [{ ...editable, disposition: { ...editable.disposition, proposalText: bad } }], paper), /invalidProposalJson/)
  }
  editable.disposition.kind = 'uncertain'
  const changed = await inventoryPayload(metadata(), [editable], paper)
  assert.equal('publication' in changed.points[0].disposition, false)
  assert.equal('proposal' in changed.points[0].disposition, false)
})

test('the editable JSON templates bind to the actual source clause and leave the Lean and scope judgments to the proposer', () => {
  const point = editPoint({ locator: 'Question 2', quote: 'Is P true?', statement: 'P', form: 'open-question' })
  const templates = reviewTemplates(point, 'https://example.org/v1.pdf', 'An example')
  const content = JSON.parse(templates.publicationText)
  const proposal = JSON.parse(templates.proposalText)
  assert.equal(content.source, point.quote)
  assert.deepEqual(content.references, [{ citation: 'An example', url: 'https://example.org/v1.pdf', locator: point.locator }])
  assert.equal(content.targetRegistration.locator, 'Question 2')
  assert.equal(content.targetRegistration.kind, 'open-question')
  assert.equal(content.leanStatement, '')
  assert.equal(proposal.clauses[0].excerpt, point.quote)
  assert.equal(proposal.review_scope.correspondence.source_statement, point.statement)
})
