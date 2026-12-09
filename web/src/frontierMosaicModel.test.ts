import assert from 'node:assert/strict'
import test from 'node:test'
import { buildFrontierMosaic, FRONTIER_MOSAIC_CELLS } from './frontierMosaicModel.ts'

function overview(provedProblems: number, disprovedProblems: number, unprovedProblems: number) {
  return { totalProblems: provedProblems + disprovedProblems + unprovedProblems, provedProblems, disprovedProblems, unprovedProblems }
}

test('an empty catalog has no cells or percentages implying work exists', () => {
  assert.deepEqual(buildFrontierMosaic(overview(0, 0, 0)), {
    ...overview(0, 0, 0), settledProblems: 0, settledPercent: '0.0%', unprovedPercent: '0.0%',
    cells: [], counts: { proved: 0, disproved: 0, unproved: 0 },
  })
})

test('one proved problem lights all 60 cells', () => {
  const model = buildFrontierMosaic(overview(1, 0, 0))
  assert.equal(FRONTIER_MOSAIC_CELLS, 60)
  assert.equal(model.settledProblems, 1)
  assert.equal(model.settledPercent, '100.0%')
  assert.equal(model.unprovedPercent, '0.0%')
  assert.deepEqual(model.cells, Array(60).fill('proved'))
  assert.deepEqual(model.counts, { proved: 60, disproved: 0, unproved: 0 })
})

test('one disproof in 1,056 problems remains visible without biasing the percentages', () => {
  const model = buildFrontierMosaic(overview(787, 1, 268))
  assert.deepEqual(model.counts, { proved: 44, disproved: 1, unproved: 15 })
  assert.equal(model.settledProblems, 788)
  assert.equal(model.settledPercent, '74.6%')
  assert.equal(model.unprovedPercent, '25.4%')
})

test('largest remainders break ties in display order and keep the three tones contiguous', () => {
  const model = buildFrontierMosaic(overview(1, 1, 5))
  assert.deepEqual(model.counts, { proved: 9, disproved: 8, unproved: 43 })
  assert.deepEqual(model.cells, [...Array(9).fill('proved'), ...Array(8).fill('disproved'), ...Array(43).fill('unproved')])
  assert.equal(model.settledPercent, '28.6%')
  assert.equal(model.unprovedPercent, '71.4%')
})

test('two rare states each get a cell for any dominant tone', () => {
  for (const weights of [[1000, 1, 1], [1, 1000, 1], [1, 1, 1000]] as const) {
    const model = buildFrontierMosaic(overview(...weights))
    assert.equal(model.cells.length, 60)
    assert.deepEqual(Object.values(model.counts), weights.map(weight => weight === 1 ? 1 : 58))
  }
})

test('valid mixes always have 60 cells and preserve every positive status', () => {
  for (const proved of [0, 1, 4, 66]) {
    for (const disproved of [0, 1, 22, 350]) {
      for (const unproved of [0, 1, 13, 1000]) {
        const model = buildFrontierMosaic(overview(proved, disproved, unproved))
        assert.equal(model.cells.length, model.totalProblems === 0 ? 0 : 60)
        for (const [tone, actual] of [['proved', proved], ['disproved', disproved], ['unproved', unproved]] as const) {
          assert.equal(model.counts[tone], model.cells.filter(cell => cell === tone).length)
          assert.equal(model.counts[tone] > 0, actual > 0)
        }
      }
    }
  }
})

test('percentages round to complementary tenths at exact half ties', () => {
  const model = buildFrontierMosaic(overview(1, 0, 1999))
  assert.equal(model.settledPercent, '0.1%')
  assert.equal(model.unprovedPercent, '99.9%')
})

test('invalid counts are rejected rather than displayed as an empty catalog', () => {
  for (const bad of [overview(-1, 2, 2), overview(1, -1, 0), overview(1, 2, -1), overview(1, 1.5, 1),
    overview(0, 0, -1), overview(1, Infinity, 0), overview(NaN, 1, 0), overview(Number.MAX_SAFE_INTEGER, 1, 1),
    { ...overview(1, 2, 3), totalProblems: 8 },
  ]) assert.throws(() => buildFrontierMosaic(bad), RangeError)
})
