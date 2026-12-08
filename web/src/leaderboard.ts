import { watchPublicSnapshot, type OpenSocket, type SnapshotState } from './liveSnapshots.ts'

type Contributor = {
  githubId: string
  login: string
  count: number
}

type Leaderboard = { updatedAt: string; formalizations: Contributor[]; openResolutions: Contributor[] }
export type LeaderboardState = SnapshotState<Leaderboard>

function validContributor(row: Partial<Contributor> | null): row is Contributor {
  return row !== null && typeof row.githubId === 'string' && /^[1-9]\d*$/.test(row.githubId)
    && typeof row.login === 'string' && row.login.trim().length > 0
    && typeof row.count === 'number' && Number.isSafeInteger(row.count) && row.count > 0
}

function validRanking(rows: unknown): rows is Contributor[] {
  return Array.isArray(rows) && rows.every(validContributor)
}

function parseSnapshot(value: unknown): Leaderboard {
  const data = value as Partial<Leaderboard> | null
  if (typeof data?.updatedAt !== 'string' || !Number.isFinite(Date.parse(data.updatedAt))
    || !validRanking(data.formalizations) || !validRanking(data.openResolutions)) {
    throw new Error('Unexpected leaderboard response.')
  }
  return { updatedAt: data.updatedAt, formalizations: data.formalizations, openResolutions: data.openResolutions }
}

export function watchLeaderboard(publish: (state: LeaderboardState) => void, request = fetch, open?: OpenSocket) {
  return watchPublicSnapshot('/api/v1/leaderboard', parseSnapshot, publish, request, open)
}
