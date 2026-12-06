import { expectedSubjectHeader } from './account.ts'
import type { Locale } from './locale.ts'
import { CatalogError, isProblemTag, validLiterature, validProblemId, type Literature, type ProblemTag } from './problems.ts'

export type HotProblem = {
  literature?: Literature
  problemId: string
  title: string
  tags: ProblemTag[]
  voteCount: number
  voted: boolean
}

const problems = '/api/v1/problems'

function isHotProblem(row: Partial<HotProblem> | null): row is HotProblem {
  return Boolean(row && typeof row.problemId === 'string' && validProblemId(row.problemId)
    && typeof row.title === 'string' && Array.isArray(row.tags)
    && row.tags.every(isProblemTag)
    && validLiterature(row.literature)
    && typeof row.voteCount === 'number' && Number.isSafeInteger(row.voteCount) && row.voteCount >= 0
    && typeof row.voted === 'boolean' && (!row.voted || row.voteCount > 0))
}

export async function readHotProblems(
  locale: Locale, subject: string | null, signal: AbortSignal, request = fetch,
): Promise<{ problems: HotProblem[]; requiresSignIn: boolean }> {
  const url = problems + '/hot?' + new URLSearchParams({ locale })
  const read = (expectedSubject: string | null) => request(url, {
    headers: { Accept: 'application/json', ...(expectedSubject === null ? {} : expectedSubjectHeader(expectedSubject)) },
    credentials: expectedSubject === null ? 'omit' : 'same-origin',
    cache: 'no-store',
    signal,
  })
  let response = await read(subject)
  const requiresSignIn = subject !== null && (response.status === 401 || response.status === 409)
  if (requiresSignIn) response = await read(null)
  if (!response.ok) throw new CatalogError(response.status)
  const data = await response.json()
  if (!Array.isArray(data?.problems) || !data.problems.every(isHotProblem)) {
    throw new Error('Unexpected hot problems response.')
  }
  return { problems: data.problems, requiresSignIn }
}

export class ProblemVoteError extends CatalogError {
  readonly code: string | undefined

  constructor(status: number, code: string | undefined) {
    super(status)
    this.code = code
  }
}

export async function voteForProblem(problemId: string, subject: string, signal: AbortSignal, request = fetch) {
  if (!validProblemId(problemId)) throw new Error('Invalid problem ID.')
  const response = await request(problems + '/' + encodeURIComponent(problemId) + '/vote', {
    method: 'PUT',
    credentials: 'same-origin',
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject) },
    cache: 'no-store',
    signal,
  })
  if (response.status !== 204) {
    const data = await response.json().catch(() => null)
    throw new ProblemVoteError(response.status, typeof data?.error === 'string' ? data.error : undefined)
  }
}
