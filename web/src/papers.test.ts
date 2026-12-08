import test from 'node:test'
import assert from 'node:assert/strict'
import { ownerActions, type Paper } from './papers.ts'

const paper: Paper = {
  id: 'frozen-round', title: 'An example', status: 'changes-requested', pointCount: 1, isOwner: true,
  sourceSha256: 'e'.repeat(64), sourceUrl: 'https://example.org/v1', points: [],
}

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
