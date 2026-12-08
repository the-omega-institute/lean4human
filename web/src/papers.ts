import { expectedSubjectHeader } from './account.ts'

export const sourceForms = ['proved-in-source', 'conjecture', 'open-question', 'definition', 'other'] as const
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
  form: typeof sourceForms[number]
  disposition?: Disposition
  reviewMaterial?: { manuscript: string; sourceDigest: string; lean: string; targetDigest: string }
}
export type EditablePoint = Omit<PaperPoint, 'disposition' | 'reviewMaterial'> & { disposition: Omit<Disposition, 'kind' | 'publication' | 'proposal'> & { kind: DispositionKind | ''; publicationText?: string; proposalText?: string } }
export type PaperSummary = { id: string; title: string; status: string; pointCount: number }
export type PlanResult = { locator: string; kind: DispositionKind; draftId?: string; problemId?: string; target?: string; publicationStage?: string }
export type Paper = PaperSummary & {
  isOwner?: boolean; paperIdentity?: string; sourceUrl: string; sourceSha256: string; points: PaperPoint[]
  supersedes?: string; planResults?: PlanResult[]; blockedReason?: string; blockedLocator?: string; executeAfter?: string; moderationReason?: string
  feedback?: { coverage: string; checks: { locator: string; faithful: boolean; evidence: string; disposition?: Disposition }[] }[]
}
export type PaperCase = {
  id: string; paperId: string; reason: string; evidence: string; restriction: string; appealStatus: string; decisionReason?: string
}
export type PaperListPage = {
  papers: PaperSummary[]; nextCursor: string | null; credits?: number; pendingLimit?: number
  governance?: { restriction: string; cases: PaperCase[] }
}

export function editPoint(point?: PaperPoint): EditablePoint {
  const { disposition, locator, quote, statement, form } = point ?? { locator: '', quote: '', statement: '', form: 'proved-in-source' }
  const { publication, proposal, ...fields } = disposition ?? { kind: '' as const, reason: '', searchEvidence: '' }
  return { locator, quote, statement, form, disposition: { ...fields,
    publicationText: publication && JSON.stringify(publication, null, 2),
    proposalText: proposal && JSON.stringify(proposal, null, 2) } }
}

export function needsTarget(kind: string) {
  return kind === 'local' || kind === 'external' || kind === 'derived'
}

export function reviewTemplates(point: EditablePoint, sourceUrl: string, paperTitle: string) {
  const reading = { motivation: '', contribution: '', credit: '' }
  const proposal = {
    reading: { en: reading, zh: reading },
    clauses: [{ id: '1', excerpt: point.quote, lean_fragment: '' }],
    review_scope: {
      correspondence: { source_statement: point.statement, definitions: '', hypotheses: '', conclusion: '', correspondence: '', scope: '' },
      domains: '', boundary_cases: '', nonvacuity: '', dependencies: '',
    },
  }
  const publication = {
    title: '', statement: point.statement, source: point.quote, assumptions: '', leanInputKind: 'proposition', leanStatement: '',
    references: [{ citation: paperTitle, url: sourceUrl, locator: point.locator }],
    translations: { zh: { title: '', statement: '' } },
    targetRegistration: {
      kind: ['open-question', 'conjecture'].includes(point.form) ? 'open-question' : 'written-result',
      authors: [], locator: point.locator, priorCredit: '', value: { en: '', zh: '' },
    },
  }
  return { publicationText: JSON.stringify(publication, null, 2), proposalText: JSON.stringify(proposal, null, 2) }
}

function inputObject(text: string | undefined, error: string): JSONObject {
  let parsed: unknown
  try { parsed = JSON.parse(text ?? '') } catch { throw new Error(error) }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error(error)
  return parsed as JSONObject
}

export async function inventoryPayload(fields: FormData, points: EditablePoint[], prior?: Paper) {
  const cleaned = points.map(({ disposition, ...point }) => {
    const { kind, reason, searchEvidence, target } = disposition
    if (!kind || !reason.trim() || !searchEvidence.trim() || (needsTarget(kind) && !target?.trim())) {
      throw new Error('invalid_paper_inventory')
    }
    const targetReview = kind === 'create' ? {
      publication: inputObject(disposition.publicationText, 'invalidPublicationJson'),
      proposal: inputObject(disposition.proposalText, 'invalidProposalJson'),
    } : {}
    return { ...point, disposition: { kind, reason, searchEvidence, ...(needsTarget(kind) ? { target } : {}), ...targetReview } }
  })
  let sourceSha256 = prior?.sourceSha256
  if (!sourceSha256) {
    const file = fields.get('file')
    if (!(file instanceof File) || file.size === 0) throw new Error('sourceFileRequired')
    const hash = await crypto.subtle.digest('SHA-256', await file.arrayBuffer())
    sourceSha256 = Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, '0')).join('')
  }
  return {
    paperIdentity: fields.get('paperIdentity'), title: fields.get('title'), sourceUrl: fields.get('url'),
    sourceSha256, points: cleaned, ...(prior ? { supersedes: prior.id } : {}),
  }
}

export function ownerActions(paper: Paper) {
  return {
    withdraw: Boolean(paper.isOwner && ['pending', 'adjudicating', 'verified'].includes(paper.status)),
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
