import assert from 'node:assert/strict'
import test from 'node:test'
import { atlasMatchesStatus, atlasPoint, atlasProblemTotal } from './paperAtlasModel.ts'

test('atlasProblemTotal sums all public problem states', () => {
  assert.equal(atlasProblemTotal({ problemCounts: { proved: 2, disproved: 1, unproved: 3, unknown: 4 } }), 10)
})

test('atlasMatchesStatus never treats an absent state as a match', () => {
  const work = { problemCounts: { proved: 1, disproved: 0, unproved: 0, unknown: 0 } }
  assert.equal(atlasMatchesStatus(work, 'all'), true)
  assert.equal(atlasMatchesStatus(work, 'proved'), true)
  assert.equal(atlasMatchesStatus(work, 'disproved'), false)
})

test('atlasPoint is deterministic and keeps points in the canvas', () => {
  assert.deepEqual(atlasPoint(0), { x: 8, y: 12 })
  assert.deepEqual(atlasPoint(5), { x: 92, y: 12 })
  assert.deepEqual(atlasPoint(6), { x: 8, y: 34 })
  assert.deepEqual(atlasPoint(3, 3, 2), { x: 8, y: 88 })
})
