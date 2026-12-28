import { z } from 'zod'
import { expectedSubjectHeader } from './account.ts'
import type { Locale } from './locale'
import { archiveProgress, readProblem, reviewStates, validProblemId } from './problems.ts'

const endpoint = '/api/v1/admin/publication-reviews'
const digest = z.string().regex(/^[a-f0-9]{64}$/)
const commit = z.string().regex(/^[a-f0-9]{40}$/)
const field = z.string().nullish()
const summary = z.object({
  id: digest, problem: z.string().refine(validProblemId), title: z.string(), repository: z.string(), commit,
  status: z.enum(reviewStates), revision: z.int().nonnegative(), version: z.int().positive(),
  executionStatus: field,
  previous: z.object({ id: digest, commit }).nullish(),
  claimedByMe: z.boolean(), leaseUntil: z.int().nullish(), reason: field, pullRequest: field,
  createdAt: z.int(), updatedAt: z.int(), doi: field,
}).refine(row => row.repository === 'lean4human/' + row.problem || row.repository === 'lean4human-staging/' + row.problem)

const page = z.object({ subject: z.string(), items: z.array(summary), nextCursor: field })
const file = z.object({ sha256: digest, bytes: z.int().positive() })
const githubId = z.string().regex(/^[1-9]\d{0,19}$/)
const event = z.object({
  action: z.string(), reason: field, evidence: field, at: z.int(), actor: field, revision: z.int(), pullRequest: field,
})
const detail = summary.safeExtend({
  work: z.object({
    problem: z.string(), repository: z.string(), commit, proof_sha: commit, first_merge: commit, first_github_id: githubId,
    github_submitter: githubId.nullish(), github_pull: z.int().positive().nullish(), target_sha256: digest,
    tex_sha256: digest, pdf: file, source: file, abstract_text: field, license: field,
    authors: z.array(z.object({ name: z.string(), affiliation: field, orcid: field })).nullish(),
    authorship: z.object({ ai_use: field, contributions: z.array(z.string()).nullish() }).nullish(),
  }),
  rightsReady: z.boolean(), rightsSource: field, evidence: field,
  consentRevision: z.int().nullish(), uploader: field, submitterRef: field,
  history: z.array(event),
}).refine(row => row.work.problem === row.problem && row.work.repository === row.repository && row.work.commit === row.commit)
const saved = detail.safeExtend({ receipt: event.extend({ requestId: z.uuidv4() }) })

export type Publication = z.infer<typeof detail>
export type SavedPublication = z.infer<typeof saved>
export type PublicationPage = z.infer<typeof page>

// Build every GitHub destination from the registered topic and exact edition. Never follow a supplied file URL.
export function releaseLinks(row: Pick<Publication, 'repository' | 'commit'>) {
  const root = 'https://github.com/' + row.repository
  const tag = 'solution-paper-' + row.commit
  const download = root + '/releases/download/' + tag
  return {
    root, release: root + '/releases/tag/' + tag, pdf: download + '/paper.pdf', source: download + '/source.zip',
    tex: root + '/blob/' + row.commit + '/paper/note.tex',
  }
}

export function topicPullRequest(review: Publication, value: string | null | undefined) {
  const prefix = releaseLinks(review).root + '/pull/'
  if (value?.startsWith(prefix) && /^[1-9]\d{0,19}$/.test(value.slice(prefix.length))) return value
}

async function reviewRequest(
  path: string, subject: string, signal: AbortSignal, request: typeof fetch, body?: string, accept = 'application/json',
) {
  signal.throwIfAborted()
  const response = await request(endpoint + path, {
    method: body ? 'POST' : 'GET', body, credentials: 'same-origin', mode: 'same-origin', redirect: 'error',
    cache: 'no-store', signal, headers: {
      Accept: accept, ...expectedSubjectHeader(subject), ...(body && { 'Content-Type': 'application/json' }),
    },
  })
  signal.throwIfAborted()
  if (response.status === 401) throw new Error('signedOut')
  if (response.status === 403) throw new Error('denied')
  if (response.status === 409) {
    const conflict = await response.json().catch(() => null)
    throw new Error(conflict?.error === 'publication_review_changed' ? 'stale' : 'accountChanged')
  }
  if (response.status !== 200) throw new Error('unavailable')
  return response
}

export async function publicationQueue(subject: string, query: URLSearchParams, signal: AbortSignal, request = fetch) {
  const filters = new URLSearchParams()
  for (const key of ['status', 'problem', 'edition', 'before']) {
    const value = query.get(key)?.trim()
    if (value) filters.set(key, value)
  }
  const response = await reviewRequest(filters.size ? '?' + filters : '', subject, signal, request)
  const data = page.parse(await response.json())
  signal.throwIfAborted()
  if (data.subject !== subject) throw new Error('accountChanged')
  return data
}

export async function publicationDetail(subject: string, id: string, signal: AbortSignal, request = fetch) {
  const response = await reviewRequest('/' + digest.parse(id), subject, signal, request)
  const data = detail.parse(await response.json())
  signal.throwIfAborted()
  if (data.id !== id) throw new Error('stale')
  return data
}

async function checkedBytes(response: Response, hash: string, size?: number) {
  const bytes = await response.arrayBuffer()
  if (!bytes.byteLength || size !== undefined && size !== bytes.byteLength) throw new Error('mismatch')
  const actual = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))
  if (Array.from(actual, byte => byte.toString(16).padStart(2, '0')).join('') !== hash) throw new Error('mismatch')
  return bytes
}

export async function publicationOriginals(subject: string, review: Publication, locale: Locale, signal: AbortSignal, request = fetch) {
  const { id, commit, revision, work } = review
  const reads = await Promise.allSettled([
    reviewRequest('/' + id + '/pdf', subject, signal, request, undefined, 'application/pdf')
      .then(response => checkedBytes(response, work.pdf.sha256, work.pdf.bytes)),
    reviewRequest('/' + id + '/tex', subject, signal, request, undefined, 'text/plain')
      .then(response => checkedBytes(response, work.tex_sha256)),
    readProblem(locale, review.problem, signal, undefined, request),
  ])
  signal.throwIfAborted()
  // Authentication failure takes precedence over a simultaneous stale or broken public file.
  for (const read of reads) {
    if (read.status === 'rejected' && ['signedOut', 'denied', 'accountChanged', 'stale'].includes(read.reason?.message))
      throw read.reason
  }
  const [document, manuscript, detail] = reads
  if (document.status !== 'fulfilled' || manuscript.status !== 'fulfilled' || detail.status !== 'fulfilled')
    throw new Error('mismatch')
  const { value: problem } = detail
  if (problem.problemId !== review.problem || problem.repository.url.replace(/\/$/, '') !== releaseLinks(review).root
    || problem.target.digest !== work.target_sha256 || problem.acceptedSolution?.mergeSha !== work.first_merge
    || problem.acceptedSolution.githubId !== work.first_github_id) throw new Error('mismatch')
  return {
    id, commit, revision, pdf: new File([document.value], 'paper.pdf', { type: 'application/pdf' }),
    tex: new TextDecoder('utf-8', { fatal: true }).decode(manuscript.value), problem,
  }
}

export type Originals = Awaited<ReturnType<typeof publicationOriginals>>
export type PublicationAction = 'claim' | 'release' | 'approve' | 'return' | 'hold' | 'reject' | 'cancel' | 'resume'
type Decision = { action: PublicationAction; reason?: string; evidence?: string; rightsVerified?: boolean; pullRequest?: string }

export function publicationActions(review: Publication): PublicationAction[] {
  switch (review.status) {
    case 'pending': case 'needs_evidence': return ['claim']
    case 'claimed':
      if (!review.leaseUntil || review.leaseUntil <= Date.now()) return ['claim']
      return review.claimedByMe ? ['release', 'approve', 'return', 'hold', 'reject'] : []
    case 'returned': return ['return']
    case 'approved': case 'publishing': case 'uncertain': {
      const actions: PublicationAction[] = review.status === 'uncertain' ? [] : ['cancel']
      const progress = archiveProgress(review.status, review.executionStatus)
      if (progress && progress !== 'reconciling') actions.unshift('resume')
      return actions
    }
    default: return []
  }
}

export function authorizationDigest(review: Publication) {
  return review.rightsReady ? digest.safeParse(review.evidence).data : undefined
}

export function mayApprove(review: Publication, files?: Originals, preview?: File) {
  const { authors, authorship, license } = review.work
  return publicationActions(review).includes('approve') && Boolean(authorizationDigest(review)) &&
    Boolean(authors?.length && authorship?.contributions?.length === authors.length && authorship.ai_use?.trim()
      && authorship.contributions.every(value => value.trim()) && license?.trim()) &&
    Boolean(files && files.pdf === preview && files.id === review.id && files.commit === review.commit && files.revision === review.revision)
}

export async function decidePublication(
  subject: string, review: Publication, input: Decision, signal: AbortSignal, files?: Originals, preview?: File, request = fetch,
) {
  const { action } = input
  if (!publicationActions(review).includes(action)) throw new Error('stale')
  const body: Decision & { expectedRightsDigest?: string } = { action }
  if (action === 'approve') {
    if (!mayApprove(review, files, preview) || !input.rightsVerified || !input.evidence?.trim() || input.evidence.length > 2000)
      throw new Error('incomplete')
    body.evidence = input.evidence.trim()
    body.rightsVerified = true
    body.expectedRightsDigest = authorizationDigest(review)
  } else if (action !== 'claim' && action !== 'release' && action !== 'resume') {
    if (!input.reason?.trim() || input.reason.length > 2000) throw new Error('incomplete')
    body.reason = input.reason.trim()
    if (action === 'return' && (input.pullRequest || review.status === 'returned')) {
      body.pullRequest = topicPullRequest(review, input.pullRequest?.trim())
      if (!body.pullRequest) throw new Error('invalidPull')
    }
  }
  const requestId = crypto.randomUUID()
  const response = await reviewRequest('/' + review.id, subject, signal, request,
    JSON.stringify({ ...body, revision: review.revision, requestId }))
  const result = saved.parse(await response.json())
  signal.throwIfAborted()
  const { receipt } = result
  if (receipt.actor !== 'browser:' + subject) throw new Error('accountChanged')
  if (receipt.requestId !== requestId || receipt.action !== action || receipt.revision !== review.revision + 1)
    throw new Error('unconfirmed')
  if (result.id !== review.id || result.commit !== review.commit || result.repository !== review.repository
    || result.revision < receipt.revision) throw new Error('stale')
  return result
}
