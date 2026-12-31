import { z } from 'zod'
import { bylineOrcid } from './paperCitation.ts'
import { watchPublicSnapshot, type OpenSocket, type SnapshotState } from './liveSnapshots.ts'
import { canonicalSiteOrigin, canonicalSiteUrl, type ResearchTask } from './agentPrompt.ts'
import { formulaMatches, claimHeading, showClaimEvidence } from './browserPolicy.ts'
import { isProductionSite, pageHref, type Locale } from './locale.ts'

const commitHash = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/

export const proofStatuses = ['unproved', 'proved', 'disproved'] as const
export type ProofStatus = (typeof proofStatuses)[number]

export const backgroundFilters = ['written-proof', 'open-as-of', 'original-conjecture', 'prior-solution', 'unknown'] as const
export type BackgroundFilter = (typeof backgroundFilters)[number]
type LiteratureRole = Exclude<BackgroundFilter, 'unknown'>
const contributionKinds = ['formalized-proof', 'independent-proof', 'open-resolution', 'special-case'] as const

export type ProblemOrigin = { proposers: string[]; year?: number; sourceYear?: number; referenceIndex: number }

export type Literature = {
  origin?: ProblemOrigin
  originalAuthors?: string[]
  roles: LiteratureRole[]
  openAsOf?: string
  contribution?: {
    kind: (typeof contributionKinds)[number]
    proofSha: string
    referenceIndex: number
    explanation: string
  }
}

// Open the portal maintainers' public issue form with references from the published work.
export function attributionCorrectionHref(
  problem: Pick<ProblemDetail, 'problemId' | 'repository' | 'inscription'>,
  portalRepository: string, title: string, prompt: string,
) {
  const issue = new URL(portalRepository + '/issues/new')
  issue.searchParams.set('template', 'bug.yml')
  issue.searchParams.set('title', title.replace('{id}', problem.problemId))
  const sources = [problem.repository.sourceUrl, problem.inscription?.pullRequestUrl,
    problem.inscription?.commitUrl, problem.inscription?.runUrl].filter(Boolean)
  issue.searchParams.set('observed', [problem.problemId, ...sources, '', prompt].join('\n'))
  return issue.href
}

function formatNames(names: string[], locale: Locale) {
  return locale === 'zh' ? names.join('、') : new Intl.ListFormat(locale).format(names)
}

export function literatureByline(literature: Literature | undefined, locale: Locale, copy: Record<string, string>) {
  const origin = literature?.origin
  const credit = origin && originByline(origin, locale, copy)
  if (origin?.proposers.length || !literature?.originalAuthors?.length) return credit
  const authors = copy.originalAuthors.replace('{names}', () => formatNames(literature.originalAuthors!, locale))
  return credit ? authors + ' · ' + credit : authors
}

export function originByline(origin: ProblemOrigin, locale: Locale, copy: Record<string, string>) {
  const names = formatNames(origin.proposers, locale)
  let template = copy.proposedBy
  if (origin.year !== undefined) template = names ? copy.proposedByYear : copy.proposedInYear
  else if (origin.sourceYear !== undefined) template = names ? copy.proposedBySourceYear : copy.sourcePublishedInYear
  return template.replace(/\{(names|year)\}/g, (_, field) => field === 'names' ? names : String(origin.year ?? origin.sourceYear))
}

export function literatureRoleLabel(role: LiteratureRole, date: string | undefined, copy: Record<string, string>) {
  if (role === 'open-as-of' && date) return copy.openOnDate.replace('{date}', date)
  return copy[role]
}

export function contributionHeading(literature: Literature | undefined, status: ProofStatus, copy: Record<string, string>) {
  const kind = literature?.contribution?.kind
  const heading = claimHeading(Boolean(kind), status !== 'unproved', kind === 'open-resolution')
  if (heading === 'hidden') return
  return copy[heading === 'resolution' ? kind + '-' + status : kind!]
}

export function contributionEvidence(problem: ProblemDetail) {
  const claim = problem.literature?.contribution
  const reference = claim && problem.references[claim.referenceIndex]
  if (!showClaimEvidence(problem.status !== 'unproved', Boolean(claim), Boolean(reference))) return
  const referenceNumber = claim!.referenceIndex + 1
  return {
    referenceNumber,
    referenceHref: '#reference-' + referenceNumber,
    commitHref: problem.repository.url.replace(/\/$/, '') + '/commit/' + claim!.proofSha,
  }
}

export function validLiterature(value: unknown): boolean {
  if (value === undefined) return true // Pages served before literature was recorded.
  if (!value || typeof value !== 'object') return false
  const { roles, openAsOf, contribution, origin, originalAuthors } = value as Partial<Literature>
  if (originalAuthors !== undefined && (!Array.isArray(originalAuthors) || !originalAuthors.length
    || !originalAuthors.every(name => typeof name === 'string' && name.trim().length > 0))) return false
  if (!Array.isArray(roles) || !roles.every(role => backgroundFilters.some(key => key !== 'unknown' && key === role))) return false
  if (origin !== undefined) {
    if (!origin || !Array.isArray(origin.proposers) || !origin.proposers.every(name => typeof name === 'string' && name.trim().length > 0)) return false
    for (const year of [origin.year, origin.sourceYear]) {
      if (year !== undefined && (!Number.isInteger(year) || year < 1 || year > 9999)) return false
    }
    if (!Number.isSafeInteger(origin.referenceIndex) || origin.referenceIndex < 0 || (!origin.proposers.length && !origin.year && !origin.sourceYear)) return false
  }
  if (roles.includes('open-as-of') && (typeof openAsOf !== 'string' || !validDate(openAsOf))) return false
  return contribution == null || (contributionKinds.includes(contribution.kind)
    && typeof contribution.explanation === 'string' && contribution.explanation.trim().length > 0
    && commitHash.test(contribution.proofSha)
    && Number.isSafeInteger(contribution.referenceIndex) && contribution.referenceIndex >= 0)
}

function validDate(value: string) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return false
  const date = new Date(value + 'T00:00:00Z')
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === value
}

export const editorialCategories = ['subject', 'source', 'form', 'collection'] as const
const computedKeys = { status: proofStatuses, background: backgroundFilters, contribution: contributionKinds }
export const tagCategories = ['status', 'background', 'contribution', ...editorialCategories] as const
export type TagCategory = (typeof tagCategories)[number]
export type TagFilter = { category: TagCategory | 'legacy'; key: string }
export type ProblemTag = { category: TagCategory; key: string; en: string; zh: string }
export type TagOption = ProblemTag & { aliases?: string[]; problemCount?: number }
export type ActiveSubject = TagOption & { category: 'subject'; problemCount: number }

export function isActiveSubject(tag: TagOption): tag is ActiveSubject {
  return tag.category === 'subject' && Number.isFinite(tag.problemCount) && (tag.problemCount ?? 0) > 0
}

export function subjectFilters(key: string): ProblemFilters {
  return { ...allProblems, tags: [{ category: 'subject', key }] }
}

export function tagName(tag: ProblemTag, locale: Locale) {
  return locale === 'zh' ? tag.zh : tag.en
}

export function isProblemTag(value: unknown): value is ProblemTag {
  if (!value || typeof value !== 'object') return false
  const tag = value as Partial<ProblemTag>
  return tagCategories.some(category => category === tag.category) &&
    typeof tag.key === 'string' && typeof tag.en === 'string' && typeof tag.zh === 'string'
}

export function tagOptions(tags: ProblemTag[], locale: Locale) {
  const seen = new Set<string>()
  const ambiguous = new Set<string>()
  for (const tag of tags) {
    const name = tagName(tag, locale)
    if (seen.has(name)) ambiguous.add(name)
    seen.add(name)
  }
  return tags.map(tag => {
    const name = tagName(tag, locale)
    return { tag, label: ambiguous.has(name) ? name + ' (' + tag.key + ')' : name }
  })
}

function validTags(tags: unknown): tags is ProblemTag[] {
  return Array.isArray(tags) && tags.every(isProblemTag)
}

export function sameTag(left: TagFilter, right: TagFilter) {
  return left.category === right.category && left.key === right.key
}

export type ProblemFilters = {
  q: string
  tags: TagFilter[]
  literatureSolution?: 'unrecorded'
  solutionPaper?: 'available' | 'doi'
  sort?: 'resolved'
  before?: string
  after?: string
}

export const allProblems: ProblemFilters = { q: '', tags: [] }

// The first trusted receipt that settled a proposition. The API omits it for unproved problems.
export type ProofInscription = {
  verdict: 'proved' | 'disproved'
  proofSha: string
  commitUrl: string
  trureturingRevision?: string
  runId: string | null
  runAttempt: number | null
  runUrl: string | null
  pullRequestNumber: string | null
  pullRequestUrl: string | null
  author: { githubId: string; login: string } | null
  verifiedAt: string
}

export type ProblemSummary = {
  literature?: Literature
  solutionPaper?: { doi?: string; recordOrigin?: string; reviewStatus?: unknown }
  publishedAt?: string | null
  inscription?: ProofInscription
  tags: ProblemTag[]
  problemId: string
  title: string
  status: ProofStatus
}
type Summary = ProblemSummary

const nullableString = (value: unknown) => value === null || typeof value === 'string'

export function validInscription(value: unknown, status: unknown): boolean {
  if (value === undefined) return true // Unproved problems and catalogs served before inscriptions.
  if (!value || typeof value !== 'object') return false
  const inscription = value as Partial<Record<keyof ProofInscription, unknown>>
  const { verdict, proofSha, commitUrl, verifiedAt, author, runAttempt, trureturingRevision } = inscription
  if ((verdict !== 'proved' && verdict !== 'disproved') || verdict !== status) return false
  if (typeof proofSha !== 'string' || !commitHash.test(proofSha) || typeof commitUrl !== 'string') return false
  if (typeof verifiedAt !== 'string' || !Number.isFinite(Date.parse(verifiedAt))) return false
  if (trureturingRevision !== undefined && typeof trureturingRevision !== 'string') return false
  if (!['runId', 'runUrl', 'pullRequestNumber', 'pullRequestUrl'].every(key => nullableString(inscription[key as keyof ProofInscription]))) return false
  if (runAttempt !== null && !Number.isSafeInteger(runAttempt)) return false
  if (author === null) return true
  if (!author || typeof author !== 'object') return false
  const { githubId, login } = author as Partial<Record<'githubId' | 'login', unknown>>
  return typeof githubId === 'string' && typeof login === 'string' && login.length > 0
}

const localInscriptionTime = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'long' })

export function inscriptionDate(inscription: Pick<ProofInscription, 'verifiedAt'>, format: 'utc-date' | 'local-time' = 'utc-date') {
  const instant = new Date(inscription.verifiedAt)
  return format === 'local-time' ? localInscriptionTime.format(instant) : instant.toISOString().slice(0, 10)
}

export function shortSha(sha: string) {
  return sha.slice(0, 12)
}

export type CatalogOverview = {
  updatedAt?: string
  totalProblems: number
  unprovedProblems: number
  provedProblems: number
  disprovedProblems: number
  inscribedDiscoverers: number
  growth?: CatalogGrowthPoint[]
}

export type CatalogGrowthPoint = {
  date: string
  totalProblems: number
  unprovedProblems: number
  provedProblems: number
  disprovedProblems: number
  publishedProblems: number
  firstSolutions: number
}

export type ProblemPage = {
  problems: Summary[]
  nextBefore: string | null
  previousAfter: string | null
}

type Reference = { citation: string; locator?: string; url?: string; role?: LiteratureRole; asOf?: string }
// What the checked proof took from the shared libraries, as its verified receipt reports it.
export type LibraryUse = {
  libraries: { name: string; revision: string; url?: string }[]
  declarations: { library: string; module: string; name: string }[]
  total: number
  complete: boolean
}

export type CitedDeclaration = { name: string; url?: string }

// Lists the declarations a proof used. A declaration links to its module source at the revision
// the proof was compiled with when its library is pinned to a GitHub commit.
export function citedDeclarations(use: unknown): { declarations: CitedDeclaration[]; unlisted: number } {
  const none = { declarations: [], unlisted: 0 }
  if (!use || typeof use !== 'object') return none
  const { libraries, declarations, total } = use as Partial<Record<keyof LibraryUse, unknown>>
  if (!Array.isArray(libraries) || !Array.isArray(declarations)) return none
  const sources = new Map<string, string>()
  for (const pin of libraries) {
    const { name, revision, url } = (pin ?? {}) as Record<string, unknown>
    if (typeof name !== 'string' || typeof revision !== 'string' || typeof url !== 'string') continue
    if (!commitHash.test(revision) || !/^https:\/\/github\.com\/[\w.-]+\/[\w.-]+$/.test(url)) continue
    sources.set(name, url + '/blob/' + revision + '/')
  }
  const cited: CitedDeclaration[] = []
  for (const entry of declarations) {
    const { library, module, name } = (entry ?? {}) as Record<string, unknown>
    if (typeof name !== 'string' || !name) continue
    const source = typeof library === 'string' ? sources.get(library) : undefined
    const path = typeof module === 'string' && module ? module.split('.') : []
    cited.push(source && path.length > 0 && path.every(Boolean)
      ? { name, url: source + path.map(encodeURIComponent).join('/') + '.lean' }
      : { name })
  }
  const unlisted = Number.isSafeInteger(total) ? Math.max(0, (total as number) - cited.length) : 0
  return { declarations: cited, unlisted }
}

export type Proof = {
  trureturingRevision?: string
  libraryUse?: LibraryUse
  proofSha: string
  commitUrl: string
  runUrl: string | null
  pullRequestUrl: string | null
  pullRequestCreatedAt?: string | null
  pullRequestNumber: string | null
  author: { githubId: string; login: string } | null
  runId: string | null
  runAttempt: number | null
}

type AcceptedSolution = {
  githubId: string
  login: string
  pullRequestNumber: string
  pullRequestUrl: string
  pullRequestCreatedAt?: string | null
  mergeSha: string
  mergeUrl: string
}

// A paper work in the knowledge graph that charts this problem. workId is the
// directory key, so the link opens that work's page.
export type ChartedWork = {
  workId: string
  title: string
  locator?: string | null
  sourceUrl?: string | null
  confirmed: boolean
}

const workIdPattern = /^[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*$/

function validChartedWork(value: unknown): value is ChartedWork {
  if (!value || typeof value !== 'object') return false
  const { workId, title, locator, sourceUrl, confirmed } = value as Partial<Record<keyof ChartedWork, unknown>>
  return typeof workId === 'string' && workIdPattern.test(workId) && workId.length <= 200
    && typeof title === 'string' && title.trim().length > 0 && typeof confirmed === 'boolean'
    && (locator == null || typeof locator === 'string')
    && (sourceUrl == null || (typeof sourceUrl === 'string' && /^https?:\/\//i.test(sourceUrl)))
}

// Keeps the readable entries of an optional upstream list. A malformed entry is
// dropped so the rest of the problem page still renders.
export function chartedWorkList(value: unknown): ChartedWork[] {
  return Array.isArray(value) ? value.filter(validChartedWork) : []
}

export type ProblemDetail = Summary & {
  chartedWorks?: ChartedWork[]
  acceptedSolution: AcceptedSolution | null
  statement: string
  source: string
  assumptions: string
  leanStatement: string
  references: Reference[]
  repository: { id: string; url: string; sourceUrl: string; proofUrl?: string; contributionUrl?: string }
  target: { id: string; digest: string; baselineSha: string; sourcePath: string; proofPath: string }
  proofs: Proof[]
  nextProofBefore: string | null
  disproofs: Proof[]
  nextDisproofBefore: string | null
}

type ProblemFormula = {
  problemId: string
  targetId: string
  baselineSha: string
  digest: string
  latex: string
}

export function problemFormula({ problemId, target }: Pick<ProblemDetail, 'problemId' | 'target'>, formulas: readonly ProblemFormula[]) {
  return formulas.find(formula => formulaMatches(formula.problemId === problemId,
    formula.targetId === target.id, formula.baselineSha === target.baselineSha, formula.digest === target.digest))?.latex
}

const originalForms: TagFilter[] = [
  { category: 'form', key: 'conjecture' },
  { category: 'form', key: 'open-question' },
]

export const latestOriginals = {
  q: '', sort: 'resolved', literatureSolution: 'unrecorded',
  tags: [...originalForms, { category: 'status', key: 'proved' }, { category: 'status', key: 'disproved' }],
} satisfies ProblemFilters

const unansweredOriginals = {
  literatureSolution: 'unrecorded',
  tags: [...originalForms, { category: 'status', key: 'unproved' }],
} satisfies Omit<ProblemFilters, 'q'>

function settledOnly(tags: TagFilter[]) {
  const statuses = tags.filter(tag => tag.category === 'status')
  return statuses.length > 0 && statuses.every(tag => tag.key === 'proved' || tag.key === 'disproved')
}

const endpoint = '/api/v1/problems'
const contributionSuffix = '/contribute'
export const maxTagFilters = 8
export const maxTagKeyBytes = 192
const legacyKeyCharacters = 80

export function validProblemId(value: string): boolean {
  if (value.length > 100) return false
  const parts = /^L4H-(\d{4})(\d{2})(\d{2})-([01]\d|2[0-3])([0-5]\d)([0-5]\d)-[0-9A-F]{4}(?:[0-9A-F]{2}){0,6}-(?=[A-Za-z0-9-]*[A-Za-z])[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*$/.exec(value)
  if (!parts || parts[0] !== value) return false
  const [, year, month, day] = parts
  if (year === '0000') return false
  const iso = `${year}-${month}-${day}`
  const utc = new Date(iso)
  return Number.isFinite(utc.getTime()) && utc.toISOString().startsWith(iso)
}

function canonicalId(value: string | null | undefined): string | undefined {
  return value && validProblemId(value) ? value : undefined
}

export function problemRoute(url: URL) {
  const params = new URLSearchParams(url.search)
  const explicitScope = [...params.keys()].some(key =>
    key.startsWith('tag.') || ['status', 'background', 'subject', 'literatureSolution', 'solutionPaper'].includes(key))
  if (!explicitScope) {
    const scope = params.has('sort') ? latestOriginals : unansweredOriginals
    appendTagParams(params, scope.tags)
    params.set('literatureSolution', scope.literatureSolution)
  }
  // Keep each legacy subject in its original cross-category OR group.
  const tags: TagFilter[] = []
  const solutionValues = params.getAll('literatureSolution')
  let invalidTags = solutionValues.length > 1 || solutionValues.some(value => value !== 'unrecorded')
  const papers = params.getAll('solutionPaper')
  if (papers.length > 1 || papers.some(value => value !== 'available' && value !== 'doi')) invalidTags = true
  const legacyStatus = params.get('status')
  const legacyBackground = params.get('background')
  for (const category of ['legacy', ...editorialCategories] as const) {
    const param = category === 'legacy' ? 'subject' : 'tag.' + category
    const values = [...new Set(params.getAll(param).filter(Boolean))].slice(0, maxTagFilters - tags.length)
    tags.push(...values.map(key => ({ category, key })))
  }
  // Old bookmarks defaulted to unproved, including editorial-only tag searches.
  const hasComputed = papers.length > 0 || Object.keys(computedKeys).some(category => params.has('tag.' + category))
  for (const category of ['status', 'background', 'contribution'] as const) {
    const values = params.getAll('tag.' + category)
    if (category === 'status') {
      if (legacyStatus && values.length) invalidTags = true
      if (values.includes('all') && values.some(value => value !== 'all')) invalidTags = true
      if (legacyStatus) values.push(legacyStatus)
      if (!hasComputed && legacyStatus !== 'all' && !proofStatuses.some(status => status === legacyStatus)) values.push('unproved')
    }
    if (category === 'background' && legacyBackground) {
      if (values.length) invalidTags = true
      values.push(legacyBackground)
    }
    for (const key of new Set(values)) {
      if (computedKeys[category].some(value => value === key)) tags.push({ category, key })
      else if (params.getAll('tag.' + category).includes(key) && !(category === 'status' && key === 'all')) invalidTags = true
    }
  }
  const sorts = params.getAll('sort')
  if (sorts.length && (sorts.length !== 1 || sorts[0] !== 'resolved' || !settledOnly(tags))) invalidTags = true
  function cursor(value: string | null) {
    if (!sorts.length) return canonicalId(value)
    const parts = value?.split(':')
    return parts?.length === 2 && /^\d{1,10}$/.test(parts[0]) && validProblemId(parts[1]) ? value! : undefined
  }
  const filters: ProblemFilters = {
    q: (params.get('q') ?? '').trim(),
    tags,
    ...(sorts.length > 0 && { sort: 'resolved' as const }),
    ...(solutionValues[0] === 'unrecorded' && { literatureSolution: 'unrecorded' as const }),
    ...((papers[0] === 'available' || papers[0] === 'doi') && { solutionPaper: papers[0] }),
    before: cursor(params.get('before')),
    after: params.has('before') ? undefined : cursor(params.get('after')),
  }
  const detail = url.pathname.split('/').slice(3).join('/')
  const contribute = detail.endsWith(contributionSuffix)
  const identifier = canonicalId(contribute ? detail.slice(0, -contributionSuffix.length) : detail)
  return { rawIdentifier: detail || undefined, identifier, contribute, filters, invalidTags }
}

function appendTagParams(params: URLSearchParams, tags: TagFilter[]) {
  for (const { category, key } of tags) params.append(category === 'legacy' ? 'subject' : 'tag.' + category, key)
}

function filterQuery(filters: ProblemFilters, locale?: Locale) {
  const params = new URLSearchParams()
  if (locale) params.set('locale', locale)
  if (!filters.tags.some(tag => tag.category === 'status')) params.set('tag.status', 'all')
  if (filters.literatureSolution) params.set('literatureSolution', filters.literatureSolution)
  if (filters.solutionPaper) params.set('solutionPaper', filters.solutionPaper)
  if (filters.sort && settledOnly(filters.tags)) params.set('sort', filters.sort)
  if (filters.q) params.set('q', filters.q)
  appendTagParams(params, filters.tags)
  if (filters.before) params.set('before', filters.before)
  if (filters.after) params.set('after', filters.after)
  const query = params.toString()
  return query ? '?' + query : ''
}

export function catalogHref(locale: Locale, filters: ProblemFilters) {
  return pageHref(locale, 'problems') + filterQuery(filters)
}

export function addTagFilter(locale: Locale, filters: ProblemFilters, { category, key: input }: TagFilter) {
  const key = input.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')
  if (!key || filters.tags.some(tag => sameTag(tag, { category, key }))) return
  if (category === 'status' || category === 'background' || category === 'contribution') {
    if (!computedKeys[category].some(value => value === key)) return
  } else if (filters.tags.filter(tag => !(tag.category in computedKeys)).length >= maxTagFilters) return
  if (/\p{Cc}/u.test(key) || (new TextEncoder().encode(key).length > maxTagKeyBytes && [...key].length > legacyKeyCharacters)) return
  return catalogHref(locale, { ...filters, before: undefined, after: undefined, tags: [...filters.tags, { category, key }] })
}

export function removeTagFilter(locale: Locale, filters: ProblemFilters, tag: TagFilter) {
  return catalogHref(locale, { ...filters, before: undefined, after: undefined, tags: filters.tags.filter(selected => !sameTag(selected, tag)) })
}

export function catalogCollections(available: ProblemTag[]) {
  const classic = available.find(tag => tag.category === 'collection' && tag.key === 'classic-problems')
  const collections: ({ name: string } & Omit<ProblemFilters, 'q'>)[] = [
    { name: 'latestOriginals', ...latestOriginals },
    { name: 'unansweredOriginals', ...unansweredOriginals },
    { name: 'hasSolutionPaper', tags: [], solutionPaper: 'available' },
    { name: 'hasPaperDoi', tags: [], solutionPaper: 'doi' },
  ]
  if (classic) collections.push({ name: 'classicProblems', tags: [classic] })
  return collections
}

export function problemHref(locale: Locale, identifier: string) {
  return pageHref(locale, 'problems') + '/' + encodeURIComponent(identifier)
}

export function contributionHref(locale: Locale, identifier: string) {
  return problemHref(locale, identifier) + contributionSuffix
}

export function canWritePaper(problem: ProblemDetail, origin = canonicalSiteOrigin) {
  // Historical staging records can link to real production PRs.
  const owner = isProductionSite(new URL(origin).hostname) ? 'lean4human' : 'lean4human-staging'
  return validProblemId(problem.problemId) && /^[a-f0-9]{64}$/.test(problem.target.digest)
    && problem.repository.url.replace(/\/$/, '') === 'https://github.com/' + owner + '/' + problem.problemId
    && (!problem.acceptedSolution || problem.status !== 'unproved')
}

export function contributionPrompt(problem: ProblemDetail, copy: Record<string, string>, site?: string): ResearchTask {
  const { problemId, repository, target } = problem
  const values: Record<string, string> = {
    problemId, repository: repository.url, targetId: target.id, baselineSha: target.baselineSha,
    sourceUrl: repository.sourceUrl, sourcePath: target.sourcePath, proofPath: target.proofPath,
  }
  const fields = copy.promptFields.replace(/\{(\w+)\}/g, (placeholder, key: string) => values[key] ?? placeholder)
  const accepted = problem.acceptedSolution
  const update = accepted && copy.updatePrompt.replace('{author}', '@' + accepted.login).replace('{mergeUrl}', accepted.mergeUrl)
  return {
    skill: 'lean4human-prove', goal: accepted ? 'update' : 'target', site,
    proofOnly: site !== undefined && !canWritePaper(problem, site),
    argument: accepted ? 'mode=update' : 'mode=auto',
    details: [fields, update].filter(Boolean).join('\n\n'),
  }
}

export function supplementPrompt(problem: ProblemDetail, copy: Record<string, string>, origin: string): ResearchTask | undefined {
  if (!problem.acceptedSolution || !canWritePaper(problem, origin)) return
  return {
    skill: 'lean4human-pr-paper', goal: 'writeup', argument: 'problem=' + problem.problemId, site: origin,
    details: [
      contributionPrompt(problem, copy).details,
      copy.targetDigest.replace('{digest}', problem.target.digest),
      canonicalSiteUrl(endpoint + '/' + encodeURIComponent(problem.problemId), origin),
      problem.acceptedSolution.pullRequestUrl,
    ].join('\n'),
  }
}

export class CatalogError extends Error {
  readonly status: number

  constructor(status: number) {
    super('Catalog API returned HTTP ' + status)
    this.status = status
  }
}

async function get<T>(url: string, signal: AbortSignal, request: typeof fetch): Promise<T> {
  const response = await request(url, { signal, headers: { Accept: 'application/json' } })
  if (!response.ok) throw new CatalogError(response.status)
  return response.json() as Promise<T>
}

function validateProofStatus(status: unknown) {
  if (!proofStatuses.some(supported => supported === status)) {
    throw new Error('Catalog API returned an unsupported proof status')
  }
}

export async function browseProblems(locale: Locale, filters: ProblemFilters & { limit?: number }, signal: AbortSignal, request = fetch) {
  const limit = filters.limit === undefined ? '' : '&limit=' + filters.limit
  const page = await get<ProblemPage>(endpoint + filterQuery(filters, locale) + limit, signal, request)
  for (const problem of page.problems) {
    validateProofStatus(problem?.status)
    if (!validLiterature(problem.literature)) throw new Error('Invalid literature record')
    if (!validInscription(problem.inscription, problem.status)) throw new Error('Invalid proof inscription')
    if (!validTags(problem.tags)) throw new Error('Invalid catalog tags')
    const paper = problem.solutionPaper
    if (paper !== undefined) {
      if (!paper || typeof paper !== 'object' || Array.isArray(paper)) delete problem.solutionPaper
      else problem.solutionPaper = paperRecord(paper.recordOrigin, paper.doi, paper.reviewStatus)
        ? { doi: paper.doi, recordOrigin: paper.recordOrigin } : {}
    }
  }
  return page
}

export async function readVerifiedExample(
  locale: Locale, status: 'proved' | 'disproved', signal: AbortSignal, request = fetch,
) {
  const query = new URLSearchParams({ locale, 'tag.status': status, limit: '1' })
  const page = await get<ProblemPage>(endpoint + '?' + query, signal, request)
  const example = page.problems[0]
  if (!example) return null
  if (example.status !== status || !validProblemId(example.problemId) ||
    typeof example.title !== 'string' || !validTags(example.tags) || !validLiterature(example.literature) ||
    !validInscription(example.inscription, example.status)) {
    throw new Error('Catalog API returned an invalid verified example')
  }
  return example
}

// Use a verified registry, not the browser hostname. Test DOIs have no public resolver.
const paperRegistries = [
  { origin: 'https://zenodo.org', prefix: '10.5281', owner: 'lean4human', publisher: 'Zenodo', test: false },
  { origin: 'https://sandbox.zenodo.org', prefix: '10.5072', owner: 'lean4human-staging', publisher: 'Zenodo Sandbox', test: true },
]

export const reviewStates = ['pending', 'claimed', 'needs_evidence', 'returned', 'rejected', 'approved',
  'publishing', 'verified', 'revoked', 'superseded', 'uncertain'] as const
const publicReviewState = z.enum(['files_only', ...reviewStates])

// Report only known execution states of the original, still-active archive job.
export function archiveProgress(state: string, executionStatus?: string | null) {
  if (state !== 'approved' && state !== 'publishing' && state !== 'uncertain') return
  if (executionStatus === 'blocked' || executionStatus === 'duplicate' ||
      executionStatus === 'uncertain' || executionStatus === 'checking' || executionStatus === 'reconciling') return executionStatus
}

export function paperRecord(origin: unknown, doi: unknown, reviewStatus?: unknown) {
  // Historical archive receipts can predate review. Never carry a DOI across an explicit new review.
  if (reviewStatus != null && reviewStatus !== 'verified') return
  const parts = typeof doi === 'string' && /^(10\.\d+)\/zenodo\.([1-9]\d*)$/.exec(doi)
  if (!parts) return
  const registry = paperRegistries.find(r => r.origin === origin && r.prefix === parts[1])
  if (!registry) return
  const url = registry.test ? registry.origin + '/records/' + parts[2] : 'https://doi.org/' + doi
  return { ...registry, doi: parts[0], url }
}

const printedText = z.string().trim().min(1).regex(/^[^\p{Cc}\p{Bidi_Control}]+$/u)
const paperAuthor = z.object({
  kind: z.enum(['personal', 'organization']), name: printedText,
  affiliation: printedText.optional().catch(undefined), orcid: z.string().optional().catch(undefined),
}).transform(({ kind, name, affiliation, orcid }) => ({
  kind, name,
  ...(affiliation && { affiliation }),
  ...(kind === 'personal' && orcid && orcid === bylineOrcid(orcid) && { orcid }),
}))
const paperBibliography = z.object({
  title: printedText, publishedOn: z.iso.datetime({ offset: true }),
  version: z.int().positive(), authors: z.array(paperAuthor).min(1),
})
export type SolutionPaper = {
  pdfUrl: string
  reviewStatus?: z.infer<typeof publicReviewState>
  recordOrigin?: string
  doi?: string
  conceptDoi?: string
  bibliography?: z.infer<typeof paperBibliography>
}
type PaperRelease = {
  repository: string; commit: string; tag: string; targetDigest: string
  pdfSha256: string; pdfUrl: string
  recordOrigin?: unknown; doi?: unknown; conceptDoi?: unknown; bibliography?: unknown; reviewStatus?: unknown
}

export async function readSolutionPaper(
  id: string, repositoryUrl: string, digest: string, signal: AbortSignal, request = fetch,
): Promise<SolutionPaper | null> {
  // Older replicas ignore view. Keep linksOnly so they never run the archive lookup.
  const path = endpoint + '/' + encodeURIComponent(id) + '/solution-paper?linksOnly=true&view=public'
  const paper = await get<PaperRelease>(path, signal, request).catch(error => {
    if (error instanceof CatalogError && error.status === 404) return null
    throw error
  })
  if (!paper || !validProblemId(id)
    || (paper.repository !== 'lean4human/' + id && paper.repository !== 'lean4human-staging/' + id)
    || 'https://github.com/' + paper.repository !== repositoryUrl.replace(/\/$/, '')
    || typeof paper.commit !== 'string' || !/^[0-9a-f]{40}$/.test(paper.commit)
    || paper.tag !== 'solution-paper-' + paper.commit || paper.targetDigest !== digest
    || ![paper.pdfSha256, digest].every(hash => typeof hash === 'string' && /^[a-f0-9]{64}$/.test(hash))
    || paper.pdfUrl !== 'https://github.com/' + paper.repository + '/releases/download/' + paper.tag + '/paper.pdf') return null
  const result: SolutionPaper = { pdfUrl: paper.pdfUrl }
  if (paper.reviewStatus != null) result.reviewStatus = publicReviewState.catch('uncertain').parse(paper.reviewStatus)
  const record = paperRecord(paper.recordOrigin, paper.doi, result.reviewStatus)
  if (record && paper.repository === record.owner + '/' + id) {
    result.doi = record.doi
    result.recordOrigin = record.origin
    const concept = paperRecord(record.origin, paper.conceptDoi)
    if (concept && concept.doi !== record.doi) result.conceptDoi = concept.doi
    const bibliography = paperBibliography.safeParse(paper.bibliography)
    if (bibliography.success) result.bibliography = bibliography.data
  }
  return result
}

export async function readProblem(
  locale: Locale, identifier: string, signal: AbortSignal, cursors?: { proofBefore: string } | { disproofBefore: string }, request = fetch,
) {
  const query = new URLSearchParams({ locale, ...cursors })
  const problem = await get<ProblemDetail>(endpoint + '/' + encodeURIComponent(identifier) + '?' + query, signal, request)
  validateProofStatus(problem?.status)
  if (!validLiterature(problem.literature)) throw new Error('Invalid literature record')
  if (!validInscription(problem.inscription, problem.status)) throw new Error('Invalid proof inscription')
  if (!validTags(problem.tags)) throw new Error('Invalid catalog tags')
  // Replicas serving older builds omit the list; keep the field absent then.
  if (problem.chartedWorks !== undefined) problem.chartedWorks = chartedWorkList(problem.chartedWorks)
  const accepted = problem.acceptedSolution
  if (accepted != null) {
    const root = problem.repository.url.replace(/\/$/, '')
    const positiveId = /^[1-9][0-9]{0,19}$/
    if (!/^https:\/\/github\.com\/[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/.test(root)
      || typeof accepted.githubId !== 'string' || !positiveId.test(accepted.githubId)
      || typeof accepted.login !== 'string' || !accepted.login.trim()
      || typeof accepted.pullRequestNumber !== 'string' || !positiveId.test(accepted.pullRequestNumber)
      || typeof accepted.mergeSha !== 'string' || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(accepted.mergeSha)
      || accepted.pullRequestUrl !== root + '/pull/' + accepted.pullRequestNumber
      || accepted.mergeUrl !== root + '/commit/' + accepted.mergeSha) {
      throw new Error('Invalid accepted solution evidence')
    }
  }
  return problem
}

const overviewCounts = ['totalProblems', 'unprovedProblems', 'provedProblems', 'disprovedProblems', 'inscribedDiscoverers'] as const
const growthCounts = ['totalProblems', 'unprovedProblems', 'provedProblems', 'disprovedProblems', 'publishedProblems', 'firstSolutions'] as const

export async function readCatalogOverview(signal: AbortSignal, request = fetch): Promise<CatalogOverview> {
  const response = await requestOverview(signal, request)
  if (!response.ok) throw new CatalogError(response.status)
  return parseOverviewSnapshot(await response.json())
}

function requestOverview(signal: AbortSignal, request: typeof fetch) {
  return request(endpoint + '/overview', {
    credentials: 'omit', headers: { Accept: 'application/json' }, signal,
  })
}

function parseOverviewSnapshot(value: unknown): CatalogOverview {
  const overview = value as Partial<Record<keyof CatalogOverview, unknown>> | null
  if (!overview || typeof overview !== 'object') throw new Error('Invalid catalog overview')
  const counts = overviewCounts.map(key => overview[key])
  if (!counts.every(count => typeof count === 'number' && Number.isSafeInteger(count) && count >= 0)) {
    throw new Error('Invalid catalog overview')
  }
  const [totalProblems, unprovedProblems, provedProblems, disprovedProblems, inscribedDiscoverers] = counts as number[]
  if (unprovedProblems + provedProblems + disprovedProblems !== totalProblems) throw new Error('Inconsistent catalog overview')
  const updatedAt = overview.updatedAt
  if (updatedAt !== undefined && (typeof updatedAt !== 'string' || !Number.isFinite(Date.parse(updatedAt)))) {
    throw new Error('Invalid catalog overview timestamp')
  }
  const growth = parseCatalogGrowth(overview.growth, updatedAt, { totalProblems, unprovedProblems, provedProblems, disprovedProblems })
  return {
    totalProblems, unprovedProblems, provedProblems, disprovedProblems, inscribedDiscoverers,
    ...(updatedAt === undefined ? {} : { updatedAt }),
    ...(growth ? { growth } : {}),
  }
}

function parseCatalogGrowth(
  value: unknown, updatedAt: unknown,
  current: Pick<CatalogOverview, 'totalProblems' | 'unprovedProblems' | 'provedProblems' | 'disprovedProblems'>,
): CatalogGrowthPoint[] | undefined {
  if (!Array.isArray(value) || !value.length || typeof updatedAt !== 'string') return
  const end = new Date(updatedAt).toISOString().slice(0, 10)
  const points: CatalogGrowthPoint[] = []
  let solutions = 0
  // Anchor the consecutive UTC range at the publication cutoff.
  let expected = Date.parse(end) - (value.length - 1) * 86_400_000
  for (const item of value) {
    if (!item || typeof item !== 'object') return
    const row = item as Partial<Record<keyof CatalogGrowthPoint, unknown>>
    if (row.date !== new Date(expected).toISOString().slice(0, 10) || !growthCounts.every(key => {
      const count = row[key]
      return typeof count === 'number' && Number.isSafeInteger(count) && count >= 0
    })) return
    const point = row as CatalogGrowthPoint
    const previous = points.at(-1)
    if (point.publishedProblems > point.totalProblems || (previous && (
      point.totalProblems - previous.totalProblems !== point.publishedProblems
      || point.provedProblems < previous.provedProblems || point.disprovedProblems < previous.disprovedProblems
    ))) return
    if (point.totalProblems !== point.unprovedProblems + point.provedProblems + point.disprovedProblems) return
    solutions += point.firstSolutions
    // An accepted receipt and the deciding receipt have independent UTC dates.
    if (solutions > point.totalProblems) return
    points.push(point)
    expected += 86_400_000
  }
  const last = points.at(-1)
  if (last?.date !== end
    || solutions > current.provedProblems + current.disprovedProblems
    || last.totalProblems !== current.totalProblems
    || last.unprovedProblems !== current.unprovedProblems
    || last.provedProblems !== current.provedProblems
    || last.disprovedProblems !== current.disprovedProblems) return
  return points
}

export type CatalogOverviewState = SnapshotState<CatalogOverview>

export function watchCatalogOverview(publish: (state: CatalogOverviewState) => void, request = fetch, open?: OpenSocket) {
  return watchPublicSnapshot(endpoint + '/overview', parseOverviewSnapshot, publish, request, open)
}

// Look up the display label of a historical selection. Keep its literal key
// in the URL: the old bookmark may describe a narrower set of problems.
export function selectedTag(options: TagOption[], key: string, category?: TagCategory) {
  const matches = options.filter(tag => (!category || tag.category === category)
    && (tag.key === key || tag.aliases?.includes(key)))
  return matches.length === 1 ? matches[0] : undefined
}

export async function readTags(locale: Locale, filters: Pick<ProblemFilters, 'tags'>, signal: AbortSignal, request = fetch) {
  const query = new URLSearchParams({ locale })
  appendTagParams(query, filters.tags)
  const { tags } = await get<{ tags: TagOption[] }>(endpoint + '/tags?' + query, signal, request)
  if (!validTags(tags) || tags.some(tag => tag.aliases !== undefined &&
    (!Array.isArray(tag.aliases) || tag.aliases.some(alias => typeof alias !== 'string')))) {
    throw new Error('Invalid catalog tags')
  }
  return tags.map(tag => {
    const value = tag.problemCount
    return { ...tag, problemCount: typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined }
  })
}
