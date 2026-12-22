import type { DiscoveryWork } from './paperDiscoveryModel'

export const atlasStatuses = ['proved', 'disproved', 'unproved', 'unknown'] as const
export type AtlasStatus = (typeof atlasStatuses)[number]

export function atlasProblemTotal(work: Pick<DiscoveryWork, 'problemCounts'>) {
  return Object.values(work.problemCounts).reduce((sum, count) => sum + count, 0)
}

export function atlasMatchesStatus(work: Pick<DiscoveryWork, 'problemCounts'>, status: AtlasStatus | 'all') {
  return status === 'all' || work.problemCounts[status] > 0
}

export function atlasPoint(index: number, columns = 6) {
  const safeColumns = Math.max(1, Math.floor(columns))
  return { x: 8 + (index % safeColumns) * (84 / Math.max(1, safeColumns - 1)), y: 12 + Math.floor(index / safeColumns) * 22 }
}
