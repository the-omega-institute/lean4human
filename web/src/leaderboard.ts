type Contributor = {
  githubId: string
  login: string
  acceptedSolutions: number
}

type ClassifiedContributor = Contributor & {
  formalizations: number
  openResolutions: number
  otherSolutions: number
}

type Leaderboard = { updatedAt: string; entries: (Contributor | ClassifiedContributor)[] }
export type LeaderboardState = { snapshot: Leaderboard | null; status: 'loading' | 'ready' | 'delayed' | 'error' }

const tenMinutes = 10 * 60 * 1000
const publicationGrace = 15_000

function isCount(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

function validContributor(row: Partial<ClassifiedContributor> | null): row is Contributor | ClassifiedContributor {
  if (!row || typeof row.githubId !== 'string' || !/^[1-9]\d*$/.test(row.githubId)
    || typeof row.login !== 'string' || !row.login.trim()
    || !isCount(row.acceptedSolutions) || row.acceptedSolutions === 0) return false
  const { formalizations, openResolutions, otherSolutions } = row
  if (formalizations === undefined && openResolutions === undefined && otherSolutions === undefined) return true
  return isCount(formalizations) && isCount(openResolutions) && isCount(otherSolutions)
    && formalizations + openResolutions + otherSolutions === row.acceptedSolutions
}

async function readSnapshot(response: Response): Promise<Leaderboard> {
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

  function schedule(delay: number, allowFollowup = true) {
    clearTimeout(timer)
    timer = setTimeout(() => void refresh(allowFollowup), delay)
  }

  async function refresh(allowFollowup = true) {
    schedule(tenMinutes - Date.now() % tenMinutes)
    pending?.abort()
    const current = new AbortController()
    pending = current
    publish({ snapshot, status: 'loading' })
    try {
      const response = await request('/api/v1/leaderboard', {
        credentials: 'omit', cache: 'no-store', headers: { Accept: 'application/json' }, signal: current.signal,
      })
      const result = response.status === 503 ? null : await readSnapshot(response)
      if (current.signal.aborted) return
      const responseDate = Date.parse(response.headers.get('Date') ?? '')
      const now = Number.isFinite(responseDate) ? responseDate : Date.now()
      const windowStart = now - now % tenMinutes
      const untilBoundary = windowStart + tenMinutes - now
      if (result && (!snapshot || Date.parse(result.updatedAt) >= Date.parse(snapshot.updatedAt))) snapshot = result
      const fresh = snapshot && Date.parse(snapshot.updatedAt) >= windowStart
      const status = !result ? 'error' : fresh ? 'ready' : 'delayed'
      // The scheduled job may still be publishing at the UTC boundary.
      if (status !== 'ready' && allowFollowup && publicationGrace < untilBoundary) schedule(publicationGrace, false)
      else schedule(untilBoundary)
      publish({ snapshot, status })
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
