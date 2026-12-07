import { expectedSubjectHeader } from './account.ts'
import type { Locale } from './locale.ts'
import { CatalogError, isProblemTag, validLiterature, validProblemId, type Literature, type ProblemTag } from './problems.ts'

export type ProblemVote = { voteCount: number; voted: boolean }

export type HotProblem = ProblemVote & {
  literature?: Literature
  problemId: string
  title: string
  tags: ProblemTag[]
}

const problems = '/api/v1/problems'

function isProblemVote(value: Partial<ProblemVote> | null): value is ProblemVote {
  return Boolean(value && typeof value.voteCount === 'number' && Number.isSafeInteger(value.voteCount) && value.voteCount >= 0
    && typeof value.voted === 'boolean' && (!value.voted || value.voteCount > 0))
}

function isHotProblem(row: Partial<HotProblem> | null): row is HotProblem {
  return Boolean(row && typeof row.problemId === 'string' && validProblemId(row.problemId)
    && typeof row.title === 'string' && Array.isArray(row.tags)
    && row.tags.every(isProblemTag)
    && validLiterature(row.literature) && isProblemVote(row))
}

function voteReadOptions(subject: string | null, signal: AbortSignal): RequestInit {
  return {
    headers: { Accept: 'application/json', ...(subject === null ? {} : expectedSubjectHeader(subject)) },
    credentials: subject === null ? 'omit' : 'same-origin',
    cache: 'no-store',
    signal,
  }
}

export async function readHotProblems(
  locale: Locale, subject: string | null, signal: AbortSignal, request = fetch,
): Promise<{ problems: HotProblem[]; requiresSignIn: boolean }> {
  const url = problems + '/hot?' + new URLSearchParams({ locale })
  const read = (expectedSubject: string | null) => request(url, voteReadOptions(expectedSubject, signal))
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

function voteUrl(problemId: string) {
  if (!validProblemId(problemId)) throw new Error('Invalid problem ID.')
  return problems + '/' + encodeURIComponent(problemId) + '/vote'
}

async function voteError(response: Response) {
  const data = await response.json().catch(() => null)
  return new ProblemVoteError(response.status, typeof data?.error === 'string' ? data.error : undefined)
}

export async function readProblemVote(problemId: string, subject: string | null, signal: AbortSignal, request = fetch): Promise<ProblemVote> {
  const response = await request(voteUrl(problemId), voteReadOptions(subject, signal))
  if (!response.ok) throw await voteError(response)
  const data = await response.json()
  if (!isProblemVote(data)) throw new Error('Unexpected vote response.')
  return data
}

export async function voteForProblem(problemId: string, subject: string, signal: AbortSignal, request = fetch) {
  const response = await request(voteUrl(problemId), {
    method: 'PUT',
    credentials: 'same-origin',
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject) },
    cache: 'no-store',
    signal,
  })
  if (response.status !== 204) throw await voteError(response)
}
