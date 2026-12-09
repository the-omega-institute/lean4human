import type { CatalogOverview } from './problems.ts'

export const FRONTIER_MOSAIC_CELLS = 60

const tones = ['proved', 'disproved', 'unproved'] as const
export type FrontierCellTone = (typeof tones)[number]

type ProblemCounts = Pick<CatalogOverview, 'totalProblems' | 'provedProblems' | 'disprovedProblems' | 'unprovedProblems'>

export interface FrontierMosaicModel extends ProblemCounts {
  settledProblems: number
  settledPercent: string
  unprovedPercent: string
  cells: FrontierCellTone[]
  counts: Record<FrontierCellTone, number>
}

export function buildFrontierMosaic(overview: ProblemCounts): FrontierMosaicModel {
  const { totalProblems, provedProblems, disprovedProblems, unprovedProblems } = overview
  const weights = [provedProblems, disprovedProblems, unprovedProblems]
  const settledProblems = provedProblems + disprovedProblems
  if (![totalProblems, ...weights].every(count => Number.isSafeInteger(count) && count >= 0)
      || settledProblems + unprovedProblems !== totalProblems) {
    throw new RangeError('Invalid frontier problem counts')
  }

  const counts = { proved: 0, disproved: 0, unproved: 0 }
  const base = { totalProblems, provedProblems, disprovedProblems, unprovedProblems, settledProblems, counts }
  if (totalProblems === 0) return { ...base, settledPercent: '0.0%', unprovedPercent: '0.0%', cells: [] }

  const total = BigInt(totalProblems)
  const quotas = tones.map((tone, index) => {
    const weight = weights[index]
    const scaled = BigInt(weight) * BigInt(FRONTIER_MOSAIC_CELLS)
    counts[tone] = Number(scaled / total)
    return { tone, weight, remainder: Number(scaled % total) }
  })
  const spare = FRONTIER_MOSAIC_CELLS - counts.proved - counts.disproved - counts.unproved
  // Stable sort keeps display order for equal remainders and equal weights.
  const byRemainder = [...quotas].sort((a, b) => b.remainder - a.remainder)
  for (const { tone } of byRemainder.slice(0, spare)) counts[tone]++

  const byWeight = [...quotas].sort((a, b) => b.weight - a.weight)
  for (const { tone, weight } of quotas) {
    if (weight === 0 || counts[tone] > 0) continue
    const donor = byWeight.find(entry => counts[entry.tone] > 1)!
    counts[donor.tone]--
    counts[tone] = 1
  }

  // Report the catalog percentages independently of the cells given to rare states.
  const settledTenths = Number((BigInt(settledProblems) * 1000n + total / 2n) / total)
  return {
    ...base,
    settledPercent: (settledTenths / 10).toFixed(1) + '%',
    unprovedPercent: ((1000 - settledTenths) / 10).toFixed(1) + '%',
    cells: tones.flatMap(tone => Array<FrontierCellTone>(counts[tone]).fill(tone)),
  }
}
