import { validProblemId } from './problems.ts'
import { watchPublicSnapshot, type OpenSocket, type SnapshotState } from './liveSnapshots.ts'

type Representative = { problemId: string; verdict: 'proved' | 'disproved' }
type Contributor = {
  githubId: string
  login: string
  count: number
  representative?: Representative
}

type Leaderboard = { updatedAt: string; formalizations: Contributor[]; openResolutions: Contributor[] }
export type LeaderboardState = SnapshotState<Leaderboard>

function parseRanking(rows: unknown): Contributor[] {
  if (!Array.isArray(rows)) throw new Error('Unexpected leaderboard response.')
  return rows.map((row: Partial<Contributor> | null) => {
    if (!row || typeof row.githubId !== 'string' || !/^[1-9]\d*$/.test(row.githubId)
      || typeof row.login !== 'string' || !row.login.trim()
      || typeof row.count !== 'number' || !Number.isSafeInteger(row.count) || row.count <= 0) {
      throw new Error('Unexpected leaderboard entry.')
    }
    const entry: Contributor = { githubId: row.githubId, login: row.login, count: row.count }
    const proof = row.representative
    if (proof && typeof proof.problemId === 'string' && validProblemId(proof.problemId)
      && (proof.verdict === 'proved' || proof.verdict === 'disproved')) {
      entry.representative = { problemId: proof.problemId, verdict: proof.verdict }
    }
    return entry
  })
}

function parseSnapshot(value: unknown): Leaderboard {
  const data = value as Partial<Leaderboard> | null
  if (typeof data?.updatedAt !== 'string' || !Number.isFinite(Date.parse(data.updatedAt))) {
    throw new Error('Unexpected leaderboard response.')
  }
  return { updatedAt: data.updatedAt, formalizations: parseRanking(data.formalizations), openResolutions: parseRanking(data.openResolutions) }
}

export function watchLeaderboard(publish: (state: LeaderboardState) => void, request = fetch, open?: OpenSocket) {
  return watchPublicSnapshot('/api/v1/leaderboard', parseSnapshot, publish, request, open)
}
