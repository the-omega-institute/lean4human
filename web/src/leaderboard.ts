type Contributor = {
  githubId: string
  login: string
  verifiedPrs: number
}

type Leaderboard = { updatedAt: string; entries: Contributor[] }
export type LeaderboardState = { snapshot: Leaderboard | null; status: 'loading' | 'ready' | 'error' }

const tenMinutes = 10 * 60 * 1000

function validContributor(row: Partial<Contributor> | null): row is Contributor {
  return row !== null && typeof row.githubId === 'string' && /^[1-9]\d*$/.test(row.githubId)
    && typeof row.login === 'string' && row.login.trim().length > 0
    && typeof row.verifiedPrs === 'number' && Number.isSafeInteger(row.verifiedPrs) && row.verifiedPrs > 0
}

async function readLeaderboard(signal: AbortSignal, request: typeof fetch): Promise<Leaderboard> {
  const response = await request('/api/v1/leaderboard', {
    credentials: 'omit', cache: 'no-store', headers: { Accept: 'application/json' }, signal,
  })
  if (!response.ok) throw new Error('Leaderboard request failed.')
  const data = await response.json()
  if (typeof data?.updatedAt !== 'string' || !Number.isFinite(Date.parse(data.updatedAt))
    || !Array.isArray(data.entries) || !data.entries.every(validContributor)) {
    throw new Error('Unexpected leaderboard response.')
  }
  return data
}

export function watchLeaderboard(publish: (state: LeaderboardState) => void, request = fetch) {
  let snapshot: Leaderboard | null = null
  let pending: AbortController | undefined
  let timer: ReturnType<typeof setTimeout>

  async function refresh() {
    clearTimeout(timer)
    timer = setTimeout(refresh, tenMinutes - Date.now() % tenMinutes)
    pending?.abort()
    const current = new AbortController()
    pending = current
    publish({ snapshot, status: 'loading' })
    try {
      const result = await readLeaderboard(current.signal, request)
      if (current.signal.aborted) return
      snapshot = result
      publish({ snapshot, status: 'ready' })
    } catch {
      if (!current.signal.aborted) publish({ snapshot, status: 'error' })
    }
  }

  void refresh()
  return {
    refresh,
    stop() {
      clearTimeout(timer)
      pending?.abort()
    },
  }
}
