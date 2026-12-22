import type { DiscoveryWork } from './paperDiscoveryModel'

export const atlasStatuses = ['proved', 'disproved', 'unproved', 'unknown'] as const
export type AtlasStatus = (typeof atlasStatuses)[number]

export function atlasProblemTotal(work: Pick<DiscoveryWork, 'problemCounts'>) {
  return Object.values(work.problemCounts).reduce((sum, count) => sum + count, 0)
}

export function atlasMatchesStatus(work: Pick<DiscoveryWork, 'problemCounts'>, status: AtlasStatus | 'all') {
  return status === 'all' || work.problemCounts[status] > 0
}

export function atlasPoint(index: number, columns = 6, rows?: number) {
  const safeColumns = Math.max(1, Math.floor(columns))
  const row = Math.floor(index / safeColumns)
  const safeRows = rows && rows > 1 ? Math.floor(rows) : 0
  const y = safeRows ? 12 + row * (76 / (safeRows - 1)) : 12 + row * 22
  return { x: 8 + (index % safeColumns) * (84 / Math.max(1, safeColumns - 1)), y }
}
