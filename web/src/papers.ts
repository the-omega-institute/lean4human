import { expectedSubjectHeader } from './account.ts'

export const dispositions = ['create', 'local', 'external', 'derived', 'uncertain'] as const
export type DispositionKind = typeof dispositions[number]
type JSONObject = Record<string, unknown>
export type Disposition = {
  kind: DispositionKind; reason: string; searchEvidence: string; target?: string
  publication?: JSONObject; proposal?: JSONObject
}
export type PaperPoint = {
  locator: string
  quote: string
  statement: string
  form: 'proved-in-source' | 'conjecture' | 'open-question' | 'definition' | 'other'
  disposition?: Disposition
  reviewMaterial?: { manuscript: string; sourceDigest: string; lean: string; targetDigest: string }
}
export type PaperSummary = { id: string; title: string; status: string; pointCount: number }
export type PlanResult = { locator: string; kind: DispositionKind; draftId?: string; problemId?: string; target?: string; publicationStage?: string }

export function roundProblemItems(points: Pick<PaperPoint, 'locator'>[], results: ReadonlyMap<string, PlanResult>) {
  return points.flatMap(({ locator }, index) => {
    const result = results.get(locator)
    if (result?.kind !== 'create' && result?.kind !== 'local') return []
    return [{ number: index + 1, result }]
  })
}

export function hasPublicProblem(result: PlanResult) {
  return Boolean(result.problemId) && (result.kind === 'local' || (result.kind === 'create' && result.publicationStage === 'ready'))
}

export type ReviewCounts = { supports: number; objections: number }
export type PaperHistoryRecord = {
  submittedAt: string
  review: (ReviewCounts & { days: (ReviewCounts & { date: string })[] }) | null
  milestones: { status: string; at: string }[]
}
export type Paper = PaperSummary & {
  history?: PaperHistoryRecord
  canWithdraw?: boolean; canProposeRevision?: boolean; canComment?: boolean; contributor?: string; approvalThreshold?: number
  isOwner?: boolean; canReportConcern?: boolean; paperIdentity?: string; sourceUrl: string; sourceSha256: string; points: PaperPoint[]
  addressedComments?: string[]
  revisionFindings?: { coverage: string; checks: { locator: string; evidence: string }[]; objectionResponse?: string }[]
  supersedes?: string; planResults?: PlanResult[]; blockedReason?: string; blockedLocator?: string; moderationReason?: string
  feedback?: { coverage: string; checks: { locator: string; faithful: boolean; evidence: string; disposition?: Disposition }[] }[]
}
export type PaperCase = {
  id: string; paperId: string; reason: string; evidence: string; restriction: string; appealStatus: string; decisionReason?: string
}
export type PaperListPage = {
  papers: PaperSummary[]; nextCursor: string | null; credits?: number; pendingLimit?: number
  governance?: { restriction: string; cases: PaperCase[] }
}

export const paperStages = ['review', 'execute', 'complete'] as const
type PhaseDisplay = {
  stage: typeof paperStages[number] | null
  tone: 'active' | 'attention' | 'success' | 'neutral'
}
const progressByStatus = {
  pending: { stage: 'review', tone: 'active' },
  adjudicating: { stage: 'review', tone: 'attention' },
  'changes-requested': { stage: 'review', tone: 'attention' },
  verified: { stage: 'execute', tone: 'active' },
  materializing: { stage: 'execute', tone: 'active' },
  blocked: { stage: 'execute', tone: 'attention' },
  completed: { stage: 'complete', tone: 'success' },
  returned: { stage: null, tone: 'attention' },
  withdrawn: { stage: null, tone: 'neutral' },
  superseded: { stage: null, tone: 'neutral' },
  accepted: { stage: null, tone: 'neutral' },
} as const satisfies Record<string, PhaseDisplay>

export function paperProgress(status: string) {
  if (!Object.hasOwn(progressByStatus, status)) {
    return { status: 'unknown', stage: null, tone: 'neutral' } as const
  }
  const known = status as keyof typeof progressByStatus
  return { status: known, ...progressByStatus[known] }
}

export function ownerActions(paper: Paper) {
  return {
    withdraw: Boolean(paper.isOwner && (paper.canWithdraw ?? ['pending', 'adjudicating', 'verified'].includes(paper.status))),
    revise: Boolean(paper.isOwner && ['changes-requested', 'returned', 'withdrawn', 'blocked'].includes(paper.status)),
  }
}

export async function paperRequest<T>(path: string, subject: string | null, options: RequestInit = {}): Promise<T> {
  const response = await fetch(path, {
    ...options, cache: 'no-store', credentials: 'same-origin',
    headers: { Accept: 'application/json', ...(subject ? expectedSubjectHeader(subject) : {}),
      ...(options.body ? { 'Content-Type': 'application/json' } : {}) },
  })
  const data = await response.json().catch(() => ({}))
  if (!response.ok) throw new Error(data.error ?? 'unavailable')
  return data as T
}

type HistoryDay = {
  date: string
  events: { status: string; at: string }[]
  review?: ReviewCounts
}

// A daily total has no position among the timestamped events on the same day.
export function paperHistoryDays(history: PaperHistoryRecord) {
  const byDate = new Map<string, HistoryDay>()
  function dayFor(date: string) {
    let day = byDate.get(date)
    if (!day) {
      day = { date, events: [] }
      byDate.set(date, day)
    }
    return day
  }
  const events = [{ status: 'submitted', at: history.submittedAt }, ...history.milestones]
  events.sort((left, right) => Date.parse(left.at) - Date.parse(right.at))
  for (const event of events) {
    const instant = Date.parse(event.at)
    if (Number.isFinite(instant)) dayFor(new Date(instant).toISOString().slice(0, 10)).events.push(event)
  }
  let undated = 0
  if (history.review) {
    undated = history.review.supports + history.review.objections
    for (const { date, supports, objections } of history.review.days) {
      dayFor(date).review = { supports, objections }
      undated -= supports + objections
    }
  }
  const days = [...byDate.values()].sort((left, right) => left.date.localeCompare(right.date))
  return { days, undated }
}
