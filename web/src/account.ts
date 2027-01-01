import { bylineName, publicByline, researchProposal, researchScopes, validResearchScopes, type ResearchByline, type ResearchScope } from './agentPrompt.ts'
import agreement from '../../api/src/research-agreement.json' with { type: 'json' }
import { z } from 'zod'
import { pageHref, type Locale } from './locale.ts'
import { paperHref } from './paperRoutes.ts'
import { bylineOrcid } from './paperCitation.ts'
import { problemHref, reviewStates, validProblemId } from './problems.ts'
import { decimalId, honorCategory, validFormFlag, proofProblemId, proofSha, proofTotals, proofVerdict, receiptTime, type HonorCategory } from './leaderboard.ts'

import type { AgentService } from './config'

export function cliServicePrompt(copy: Record<string, string>, origin: string, service?: AgentService, personalPapers = false): string | null {
  if (new URL(origin).protocol !== 'https:') return null
  let goal = copy.cliPublic
  if (service?.catalogSlug) goal = copy.cliCatalog
  else if (service) goal = personalPapers ? copy.cliPapers : copy.cliShared
  const values: Record<string, string> = { origin, id: service?.id ?? '', slug: service?.catalogSlug ?? '' }
  return goal.replace(/\{(origin|id|slug)\}/g, (_, key: string) => values[key])
}

export type BrowserSession = {
  enabled: boolean
  hostedNyxID?: boolean
  user: { subject: string; name: string | null } | null
}

type BrowserAccountState = {
  session: BrowserSession | null
  displayIdentity?: string
  // A signed task stays on its route even if another tab signs the user out.
  needsGuestChoice?: boolean
}

export function updateBrowserAccount(
  previous: BrowserAccountState, result: BrowserSession | 'unavailable' | 'changed' | 'new-github-task',
): BrowserAccountState {
  if (result === 'new-github-task') {
    return previous.session?.user === null ? { ...previous, needsGuestChoice: false } : previous
  }
  if (result === 'unavailable') return { ...previous, session: null }
  if (result === 'changed') return { session: null, needsGuestChoice: previous.needsGuestChoice }
  return {
    session: result,
    displayIdentity: result.user?.name?.trim() || result.user?.subject,
    needsGuestChoice: !!result.user || previous.needsGuestChoice,
  }
}

export const accountChannelName = 'chrono-app:account'

export function expectedSubjectHeader(subject: string) {
  return { 'X-Chrono-Expected-Subject': encodeURIComponent(subject) }
}

class AccountResponseError extends Error {
  readonly status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

export async function readAccountSample<T>(path: string, schema: z.ZodType<T>, subject: string, signal: AbortSignal, request: typeof fetch = fetch) {
  const response = await request(path, {
    credentials: 'same-origin', cache: 'no-store', signal,
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject) },
  })
  if (!response.ok) {
    const errors: Record<number, string> = { 401: 'signedOut', 403: 'denied', 409: 'accountChanged' }
    throw new AccountResponseError(response.status, errors[response.status] ?? 'unavailable')
  }
  const data = schema.parse(await response.json())
  if (data && typeof data === 'object' && 'subject' in data && data.subject !== subject) throw new Error('accountChanged')
  return data
}

export function signInHref(locale: string, returnTo?: 'agent-activity'): string {
  const params = new URLSearchParams({ lang: locale })
  if (returnTo) params.set('returnTo', returnTo)
  return '/api/auth/nyxid/login?' + params
}

// Only remember where to resume in this tab. A login never supplies consent.
const researchLogin = 'lean4human:research-login'

export function rememberResearchLogin() {
  try { sessionStorage.setItem(researchLogin, String(Date.now())) } catch { /* Manual return still works. */ }
}

export function takeResearchLogin() {
  try {
    const started = Number(sessionStorage.getItem(researchLogin))
    sessionStorage.removeItem(researchLogin)
    const elapsed = Date.now() - started
    return started > 0 && elapsed >= 0 && elapsed < 15 * 60_000
  } catch { return false }
}

export function authNotice(marker: string | null): string {
  switch (marker) {
    case 'serviceSignIn':
    case 'serviceUnavailable':
    case 'cancelled':
    case 'failed':
    case 'unavailable': return marker
    default: return ''
  }
}

export async function requestSession(
  action: 'session' | 'logout', signal?: AbortSignal, request: typeof fetch = fetch, expectedSubject?: string,
): Promise<BrowserSession> {
  const response = await request('/api/auth/nyxid/' + action, {
    method: action === 'logout' ? 'POST' : 'GET', credentials: 'same-origin',
    headers: { Accept: 'application/json', ...(expectedSubject === undefined ? {} : expectedSubjectHeader(expectedSubject)) },
    cache: 'no-store', signal,
  })
  if (!response.ok) throw new Error('The session API returned HTTP ' + response.status + '.')
  const data = await response.json()
  if (typeof data?.enabled !== 'boolean') throw new Error('Unexpected session response.')
  const provider = data.hostedNyxID === true ? { hostedNyxID: true } : {}
  if (data.user === null) return { ...provider, enabled: data.enabled, user: null }
  if (action !== 'session' || !data.enabled || typeof data.user?.subject !== 'string' ||
      !data.user.subject || !(data.user.name === null || typeof data.user.name === 'string')) {
    throw new Error('Unexpected session response.')
  }
  return { ...provider, enabled: true, user: { subject: data.user.subject, name: data.user.name } }
}

export const submissionQuota = z.strictObject({
  base: z.int32().positive(), creditsPerSlot: z.int32().positive(), cap: z.int32().positive(),
}).refine(({ base, cap }) => base <= cap)

export const orcidReward = z.int32().nonnegative()
const orcidAccount = z.object({
  enabled: z.boolean(),
  orcid: z.string().regex(/^(?:[0-9]{4}-){3}[0-9]{3}[0-9X]$/).nullable(),
  reward: orcidReward,
})

export function readOrcidAccount(subject: string, signal: AbortSignal, request: typeof fetch = fetch) {
  return readAccountSample('/api/v1/account/orcid', orcidAccount, subject, signal, request)
}

const zenodoItem = z.object({
  problem: proofProblemId,
  commit: z.string().regex(/^[0-9a-f]{40}$/),
  title: z.string(),
  state: z.enum([...reviewStates, 'files_only', 'blocked', 'duplicate', 'checking']),
  executionStatus: z.string().nullish(),
  doi: z.string().regex(/^10\.(5281|5072)\/zenodo\.[1-9]\d{0,19}$/).optional().catch(undefined),
  recordOrigin: z.string().nullish(),
  repository: z.string().nullish(),
  pull: z.int().positive().nullish(),
})
const zenodoBatch = z.object({
  batch: z.string().min(1),
  phase: z.enum(['submitted', 'paused', 'completed']),
  items: z.array(zenodoItem),
})
const zenodoProgress = z.strictObject({ batches: z.array(zenodoBatch) })
export type ZenodoBatch = z.infer<typeof zenodoBatch>

export async function readZenodoSubmissions(subject: string, signal: AbortSignal, request: typeof fetch = fetch) {
  const { batches } = await readAccountSample('/api/v1/account/zenodo-submissions', zenodoProgress, subject, signal, async (url, init) => {
    const response = await request(url, { ...init, mode: 'same-origin', redirect: 'error' })
    if (response.ok && response.status !== 200) throw new Error('unavailable')
    return response
  })
  signal.throwIfAborted()
  return batches.filter(batch => batch.items.length > 0)
}

const preferencesPath = '/api/v1/account/paper-preferences'

export function homeResearchChoice(selection: readonly ResearchScope[], author: ResearchByline, guest: boolean) {
  const mandate = researchProposal(selection, author)
  // A guest can revisit the same checkboxes even if a blank byline narrowed the goal.
  // Signed-in users reopen their saved permissions and never expand them from a draft.
  return { mandate, editScopes: guest ? [...selection] : mandate.scopes }
}

export function homeResearchTarget(
  scopes: readonly ResearchScope[], accepted: ReturnType<typeof homeResearchChoice> | undefined, copyNumber: number,
  confirmedByline?: ResearchByline,
) {
  if (accepted) return { current: accepted.mandate, copyAfterSave: copyNumber }
  return { current: scopes.length ? researchProposal(scopes, confirmedByline) : undefined, copyAfterSave: undefined }
}

// A draft never carries the scope or a record of agreement. Reopening always needs a choice.
const guestDraftKey = 'lean4human:byline-draft'
const draftFields = z.strictObject({ name: z.string(), orcid: z.string() })

export function guestDraft(): ResearchByline | undefined {
  try {
    const value = sessionStorage.getItem(guestDraftKey)
    if (value) {
      const draft = publicByline(draftFields.parse(JSON.parse(value)))
      if (typeof draft === 'object') return draft
    }
  } catch { /* Blocked storage or an unfamiliar draft. */ }
}

export function rememberGuestDraft(value?: ResearchByline) {
  try {
    if (value) sessionStorage.setItem(guestDraftKey, JSON.stringify(value))
    else sessionStorage.removeItem(guestDraftKey)
  } catch { /* The current page works without storage. */ }
}

// Reuse only a byline the user confirmed for this tab and still-current consent.
const homeBylineKey = 'lean4human:confirmed-home-byline'
const homeByline = z.strictObject({
  subject: z.string(),
  revision: z.int().positive(),
  termsDigest: z.string(),
  byline: draftFields,
})
type ConsentReference = Pick<ResearchDecision, 'revision' | 'termsDigest' | 'scopes'>

function storedHomeByline() {
  try {
    const value = sessionStorage.getItem(homeBylineKey)
    if (value) return homeByline.parse(JSON.parse(value))
  } catch { /* An unreadable confirmation cannot be restored. */ }
}

export function clearHomeResearchByline(unlessSubject?: string) {
  if (unlessSubject !== undefined && storedHomeByline()?.subject === unlessSubject) return
  try { sessionStorage.removeItem(homeBylineKey) } catch { /* Storage may be blocked. */ }
}

export function rememberHomeResearchByline(subject: string, decision: ConsentReference, byline?: ResearchByline) {
  if (!byline) {
    clearHomeResearchByline()
    return
  }
  const { revision, termsDigest } = decision
  try {
    sessionStorage.setItem(homeBylineKey, JSON.stringify({ subject, revision, termsDigest, byline }))
  } catch { /* The confirmed goal still works on the current page. */ }
}

export function restoreHomeResearchByline(subject: string, decision: ConsentReference) {
  const saved = storedHomeByline()
  if (saved?.subject === subject && saved.revision === decision.revision &&
    saved.termsDigest === decision.termsDigest && decision.scopes.includes('github')) {
    const byline = publicByline(saved.byline)
    if (typeof byline === 'object') return byline
  }
  clearHomeResearchByline()
}

// A saved linked preference can outlive the binding. Keep the other fields editable.
const paperPreferences = z.strictObject({
  revision: z.int().nonnegative(),
  mode: z.enum(['lean', 'paper', 'doi']),
  authorName: z.string().refine(name => bylineName(name) === name),
  orcidSource: z.enum(['none', 'linked', 'manual']),
  orcid: z.string().refine(id => bylineOrcid(id) === id).nullable(),
}).refine(({ orcidSource, orcid }) => orcidSource === 'linked' || (orcidSource === 'none') === (orcid === null))
export type PaperPreferences = z.infer<typeof paperPreferences>

export async function readPaperPreferences(
  subject: string, signal: AbortSignal, request: typeof fetch = fetch,
): Promise<PaperPreferences> {
  const value = await readAccountSample(preferencesPath, paperPreferences, subject, signal, request)
  signal.throwIfAborted()
  return value
}

export async function researchBylineCandidate(
  subject: string, signal: AbortSignal, request: typeof fetch = fetch,
): Promise<ResearchByline> {
  const { authorName, orcid } = await readPaperPreferences(subject, signal, request)
  // An unavailable fallback must not discard the other field. Identity errors still stop prefill.
  const unavailable = (error: unknown) => {
    if (error instanceof TypeError || (error instanceof AccountResponseError && error.status >= 500)) return null
    throw error
  }
  // The binding API exposes a verified login and numeric ID. Never infer a name from the session.
  const [github, binding] = await Promise.all([
    authorName ? null : requestGitHubAccount('status', subject, { signal, request }).catch(unavailable),
    orcid ? null : readOrcidAccount(subject, signal, request).catch(unavailable),
  ])
  signal.throwIfAborted()
  return {
    name: authorName || github?.identity?.login || '',
    orcid: orcid ?? bylineOrcid(binding?.orcid ?? '') ?? '',
  }
}

export async function savePaperPreferences(
  subject: string, draft: PaperPreferences, signal: AbortSignal, request: typeof fetch = fetch,
): Promise<PaperPreferences> {
  const { mode, revision, orcidSource } = draft
  const authorName = bylineName(draft.authorName)
  if (authorName === null) throw new Error('invalidName')
  const orcid = orcidSource === 'none' ? null : bylineOrcid(draft.orcid ?? '')
  if (orcidSource === 'manual' && !orcid) throw new Error('invalidOrcid')
  if (orcidSource === 'linked' && !orcid) throw new Error('orcidNotLinked')
  const value = paperPreferences.parse({ mode, revision, authorName, orcidSource, orcid })
  const response = await request(preferencesPath, {
    method: 'PUT', signal, credentials: 'same-origin', mode: 'same-origin', cache: 'no-store',
    headers: { Accept: 'application/json', 'Content-Type': 'application/json', ...expectedSubjectHeader(subject) },
    // A linked iD must come from the browser account's binding, never from the client.
    body: JSON.stringify({ ...value, orcid: orcidSource === 'manual' ? orcid : null }),
  })
  if (!response.ok) {
    if (response.status === 401) throw new Error('signedOut')
    if (response.status === 403) throw new Error('denied')
    if (response.status === 409) {
      const reason = (await response.json().catch(() => null))?.error
      throw new Error(reason === 'paper_preferences_revision_conflict' ? 'conflict' : 'accountChanged')
    }
    if (response.status === 400 || response.status === 422) {
      const reason = (await response.json().catch(() => null))?.error
      if (reason === 'orcid_not_linked') throw new Error('orcidNotLinked')
      if (reason === 'invalid_author_name') throw new Error('invalidName')
      if (reason === 'invalid_orcid') throw new Error('invalidOrcid')
      throw new Error('invalidPreferences')
    }
    throw new Error('unavailable')
  }
  const receipt = paperPreferences.parse(await response.json())
  signal.throwIfAborted()
  if (receipt.revision !== revision + 1 || receipt.mode !== mode || receipt.authorName !== authorName ||
      receipt.orcidSource !== orcidSource || receipt.orcid !== orcid) throw new Error('unconfirmed')
  return receipt
}

function orcidNotice(marker: string | null) {
  switch (marker) {
    case 'linked': return 'orcidUnconfirmed'
    case 'cancelled': return 'orcidCancelled'
    case 'conflict': return 'orcidConflict'
    case 'failed': return 'orcidFailed'
    case 'unavailable': return 'orcidUnavailable'
    default: return ''
  }
}

export function orcidAccountView({ enabled, orcid, reward }: z.infer<typeof orcidAccount>, locale: Locale, marker: string | null) {
  // Only the account read confirms the one-time credit. The callback is a hint.
  if (orcid) return { kind: 'linked', orcid, href: 'https://orcid.org/' + orcid, reward } as const
  if (!enabled) return { kind: 'disabled' } as const
  return {
    kind: 'unlinked', action: '/api/auth/orcid/start?' + new URLSearchParams({ locale }), notice: orcidNotice(marker), reward,
  } as const
}

export type GitHubAccountStatus = {
  enabled: boolean
  identity: { githubId: string; login: string } | null
  delegation: 'none' | 'temporary' | 'renewable' | 'expired' | 'unavailable'
  renewRequested: boolean
  accessExpiresAt: number | null
  refreshExpiresAt: number | null
}

export function githubNotice(marker: string | null): string {
  switch (marker) {
    case 'cancelled': return 'githubCancelled'
    case 'conflict': return 'githubConflict'
    case 'failed': return 'githubFailed'
    case 'unavailable': return 'githubUnavailable'
    default: return ''
  }
}

type GitHubAccountOptions = { signal?: AbortSignal; locale?: string; request?: typeof fetch }

export function requestGitHubAccount(action: 'status', subject: string, options?: GitHubAccountOptions): Promise<GitHubAccountStatus>
export function requestGitHubAccount(action: 'start', subject: string, options?: GitHubAccountOptions): Promise<string>
export function requestGitHubAccount(action: 'unlink' | 'stop', subject: string, options?: GitHubAccountOptions): Promise<void>
export async function requestGitHubAccount(
  action: 'status' | 'start' | 'unlink' | 'stop', subject: string, { signal, locale, request = fetch }: GitHubAccountOptions = {},
): Promise<GitHubAccountStatus | string | void> {
  let endpoint = action === 'stop' ? 'delegation' : 'identity'
  if (action === 'start') {
    endpoint = 'start?' + new URLSearchParams({ lang: locale ?? '', delegate: 'true', renew: 'true' })
  }
  const response = await request('/api/auth/github/' + endpoint, {
    method: action === 'status' ? 'GET' : action === 'start' ? 'POST' : 'DELETE',
    credentials: 'same-origin',
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject) },
    cache: 'no-store',
    signal,
  })
  if (!response.ok) {
    if (response.status === 401 && (await response.json()).error === 'reauthentication_required') {
      throw new Error('reauthentication_required')
    }
    throw new AccountResponseError(response.status, 'The GitHub account API returned HTTP ' + response.status + '.')
  }
  if (action === 'unlink' || action === 'stop') {
    if (response.status !== 204) throw new Error('GitHub account change was not confirmed.')
    return
  }
  const data = await response.json()
  if (action === 'start') {
    if (typeof data?.authorizeUrl !== 'string') throw new Error('Missing GitHub authorization URL.')
    const url = new URL(data.authorizeUrl)
    if (url.origin !== 'https://github.com' || url.pathname !== '/login/oauth/authorize' || url.username || url.password) {
      throw new Error('Unexpected GitHub authorization URL.')
    }
    return url.href
  }
  if (typeof data?.enabled !== 'boolean' || typeof data.renewRequested !== 'boolean'
    || !['none', 'temporary', 'renewable', 'expired', 'unavailable'].includes(data.delegation)
    || ![data.accessExpiresAt, data.refreshExpiresAt].every(t => t === null || (Number.isSafeInteger(t) && t > 0 && t <= 8640000000000))) {
    throw new Error('Unexpected GitHub account response.')
  }
  const { enabled, renewRequested, accessExpiresAt, refreshExpiresAt } = data
  const status = { enabled, delegation: data.delegation, renewRequested, accessExpiresAt, refreshExpiresAt }
  if (data.identity === null) return { ...status, identity: null }
  const { githubId, login } = data.identity ?? {}
  if (typeof githubId !== 'string' || !/^[1-9][0-9]*$/.test(githubId) || typeof login !== 'string' || !login) {
    throw new Error('Unexpected GitHub identity.')
  }
  return { ...status, identity: { githubId, login } }
}

const leaderboardParticipation = z.object({
  githubId: decimalId, participating: z.boolean(), revision: z.number().int().nonnegative(),
})
export type LeaderboardParticipation = z.infer<typeof leaderboardParticipation>

export async function requestLeaderboardParticipation(
  subject: string, githubId: string, signal: AbortSignal,
  change?: Pick<LeaderboardParticipation, 'participating' | 'revision'>, request: typeof fetch = fetch,
): Promise<LeaderboardParticipation> {
  const response = await request('/api/v1/account/leaderboard', {
    method: change ? 'PUT' : 'GET', signal, credentials: 'same-origin', mode: 'same-origin', cache: 'no-store',
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject),
      ...(change && { 'Content-Type': 'application/json' }) },
    body: change && JSON.stringify({ githubId, participating: change.participating, revision: change.revision }),
  })
  if (!response.ok) {
    if (response.status === 401) throw new Error('signedOut')
    if (response.status === 409) {
      const reason = (await response.json().catch(() => null))?.error
      if (reason === 'github_binding_changed' || reason === 'account_changed' ||
        reason === 'leaderboard_settings_conflict') throw new Error(reason)
    }
    throw new Error('unavailable')
  }
  const confirmed = leaderboardParticipation.parse(await response.json())
  signal.throwIfAborted()
  if (confirmed.githubId !== githubId) throw new Error('github_binding_changed')
  if (change && (confirmed.revision !== change.revision + 1 ||
    confirmed.participating !== change.participating)) throw new Error('unconfirmed')
  return confirmed
}

export type RankingState = 'loading' | 'rankingSessionChanged' | 'rankingBindingChanged'
  | 'rankingReadError' | 'rankingSaveError' | 'rankingConflict'
  | { phase: 'ready' | 'saving' | 'saved'; value: LeaderboardParticipation }

// One editor lives for one verified session and binding. A failed PUT may have
// reached the server, so only a new read can supply the next writable version.
export function leaderboardEditor(
  subject: string, githubId: string, signal: AbortSignal, publish: (state: RankingState) => void,
  request: typeof fetch = fetch,
) {
  let confirmed: LeaderboardParticipation | undefined
  let pending = false
  async function synchronize(previous?: LeaderboardParticipation) {
    if (pending || signal.aborted) return
    pending = true
    confirmed = undefined
    publish(previous ? { phase: 'saving', value: previous } : 'loading')
    try {
      const change = previous && { participating: !previous.participating, revision: previous.revision }
      const value = await requestLeaderboardParticipation(subject, githubId, signal, change, request)
      if (signal.aborted) return
      confirmed = value
      publish({ phase: previous ? 'saved' : 'ready', value })
    } catch (cause) {
      if (signal.aborted) return
      const code = cause instanceof Error ? cause.message : ''
      if (code === 'signedOut' || code === 'account_changed') publish('rankingSessionChanged')
      else if (code === 'github_binding_changed') publish('rankingBindingChanged')
      else if (code === 'leaderboard_settings_conflict') publish('rankingConflict')
      else publish(previous ? 'rankingSaveError' : 'rankingReadError')
    } finally {
      pending = false
    }
  }
  return { reload: () => synchronize(), toggle: () => confirmed && synchronize(confirmed) }
}

export type ProofContribution = {
  problemId: string
  problemTitle: string
  firstAccepted?: boolean
  verdict?: 'proved' | 'disproved'
  category?: HonorCategory
  otherSourceForm?: boolean
  repositoryId: string
  pullRequestNumber: string
  proofSha: string
  pullRequestUrl: string
  pullRequestCreatedAt?: string | null
  commitUrl: string
  runUrl: string
}

export type ContributionPage = {
  githubId: string
  contributions: ProofContribution[]
  nextCursor: string | null
}

const contributionId = /^[1-9][0-9]{0,19}$/
const githubRun = /^https:\/\/github\.com\/[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+\/actions\/runs\/[1-9][0-9]*\/attempts\/[1-9][0-9]*$/

function isContribution(row: Partial<ProofContribution> | null): row is ProofContribution {
  if (!row ||
      typeof row.problemId !== 'string' || !validProblemId(row.problemId) ||
      typeof row.problemTitle !== 'string' || !row.problemTitle ||
      (row.firstAccepted !== undefined && typeof row.firstAccepted !== 'boolean') ||
      (row.verdict !== undefined && !proofVerdict.safeParse(row.verdict).success) ||
      (row.category !== undefined && !honorCategory.safeParse(row.category).success) ||
      (row.otherSourceForm !== undefined && typeof row.otherSourceForm !== 'boolean') || !validFormFlag(row) ||
      typeof row.repositoryId !== 'string' || !contributionId.test(row.repositoryId) ||
      typeof row.pullRequestNumber !== 'string' || !contributionId.test(row.pullRequestNumber) ||
      typeof row.proofSha !== 'string' || !/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(row.proofSha) ||
      typeof row.runUrl !== 'string' || !githubRun.test(row.runUrl)) return false
  const repository = row.runUrl.split('/').slice(0, 5).join('/')
  return row.pullRequestUrl === repository + '/pull/' + row.pullRequestNumber &&
    row.commitUrl === repository + '/commit/' + row.proofSha
}

export async function readContributions(
  subject: string, githubId: string,
  { locale, cursor, signal, request = fetch }: { locale: Locale; cursor?: string; signal?: AbortSignal; request?: typeof fetch },
): Promise<ContributionPage> {
  const query = new URLSearchParams({ locale })
  if (cursor !== undefined) query.set('cursor', cursor)
  const response = await request('/api/v1/account/contributions?' + query, {
    credentials: 'same-origin', cache: 'no-store', signal,
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject) },
  })
  if (response.status === 409) throw new Error('github_binding_changed')
  if (!response.ok) throw new Error('The contributions API returned HTTP ' + response.status + '.')
  const data = await response.json()
  if (data?.githubId !== undefined && data.githubId !== githubId) throw new Error('github_binding_changed')
  if (data?.githubId !== githubId || !Array.isArray(data.contributions) ||
      !data.contributions.every(isContribution) ||
      !(data.nextCursor === null || (typeof data.nextCursor === 'string' &&
        /^[1-9][0-9]{0,19}:[1-9][0-9]{0,19}$/.test(data.nextCursor)))) {
    throw new Error('Unexpected contribution response.')
  }
  return data
}

export type MilestoneVisibility = 'public_named' | 'public_pseudonymous' | 'private_only'
export const ALL_MILESTONE_KINDS = [
  { kind: 'first_verified_proof', visibility: 'public_named' },
  { kind: 'first_accepted_solution', visibility: 'public_named' },
  { kind: 'first_open_resolution', visibility: 'public_named' },
  { kind: 'first_formalization', visibility: 'public_named' },
  { kind: 'first_accepted_paper', visibility: 'public_pseudonymous' },
  { kind: 'first_credited_correction', visibility: 'public_pseudonymous' },
  { kind: 'first_independent_review', visibility: 'private_only' },
  { kind: 'first_confirmed_objection', visibility: 'private_only' },
] as const satisfies readonly { kind: string; visibility: MilestoneVisibility }[]
export type MilestoneKind = typeof ALL_MILESTONE_KINDS[number]['kind']

const count = z.number().int().nonnegative()
const latestEvidence = z.object({
  repositoryId: decimalId,
  problemId: proofProblemId.optional(),
  pullRequestNumber: decimalId,
  proofSha,
  verdict: proofVerdict,
  verifiedAt: receiptTime,
})
const proofHonors = proofTotals.safeExtend({
  linked: z.boolean(),
  githubId: decimalId.optional(),
  verifiedPullRequests: count,
  latestEvidence: latestEvidence.optional(),
}).refine(({ linked, githubId }) => linked || githubId === undefined)
const honorRestriction = z.object({
  status: z.enum(['normal', 'downgraded', 'banned']),
  reason: z.string().optional(),
  until: receiptTime.optional(),
})
// The receipt behind one personal paper honor: a round the caller may read, or
// the private activity view when the round is restricted.
const paperLatestEvidence = z.object({
  targetKind: z.enum(['paper_round', 'paper_activity']),
  roundId: z.string().min(1),
  role: z.enum(['curator', 'corrector', 'reviewer', 'objector']),
  title: z.string().optional(),
  locator: z.string().optional(),
  at: receiptTime.optional(),
})
const chartedEdges = z.object({ create: count, local: count, external: count, derived: count })
const paperHonors = z.object({
  latestEvidence: paperLatestEvidence.optional(),
  chartedEdges: chartedEdges.optional(),
  submittedRounds: count,
  acceptedRounds: count,
  creditedCorrections: count,
  independentReviews: count,
  confirmedObjections: count,
  activeAssignments: count,
  nextAssignmentExpiresAt: receiptTime.optional(),
  credits: z.number().int(),
  pendingLimit: count,
  restriction: honorRestriction,
  activeCases: count,
  openAppeals: count,
})
const honorEvidenceRef = z.object({
  targetKind: z.enum(['problem', 'paper_round', 'paper_activity']),
  targetId: z.string().min(1),
  title: z.string().optional(),
  pullRequestNumber: decimalId.optional(),
  proofSha: proofSha.optional(),
  verdict: proofVerdict.optional(),
  locator: z.string().optional(),
})
const honorMilestone = z.object({
  kind: z.enum(ALL_MILESTONE_KINDS.map(({ kind }) => kind)),
  visibility: z.enum(['public_named', 'public_pseudonymous', 'private_only']),
  at: receiptTime.nullable(),
  evidence: honorEvidenceRef.optional(),
}).refine(({ kind, visibility }) => ALL_MILESTONE_KINDS.some(item => item.kind === kind && item.visibility === visibility))
const accountHonors = z.object({
  proofs: proofHonors,
  papers: paperHonors,
  milestones: z.array(honorMilestone)
    .refine(rows => new Set(rows.map(({ kind }) => kind)).size === rows.length),
})

export type LatestEvidence = z.infer<typeof latestEvidence>
export type ProofHonors = z.infer<typeof proofHonors>
export type HonorRestriction = z.infer<typeof honorRestriction>
export type PaperHonors = z.infer<typeof paperHonors>
export type HonorMilestone = z.infer<typeof honorMilestone>
export type HonorEvidenceRef = z.infer<typeof honorEvidenceRef>
export type PaperLatestEvidence = z.infer<typeof paperLatestEvidence>
export type AccountHonors = z.infer<typeof accountHonors>

const roundId = /^[\da-f]{24}$/i
const activityHref = (locale: Locale) => pageHref(locale, 'account/agent-activity')

// One click from a personal honor to its receipt. A private-only milestone
// always opens the private activity view; an identifier the page routes
// cannot address yields no link rather than a broken one.
export function honorEvidenceHref(
  locale: Locale, evidence: Pick<HonorEvidenceRef, 'targetKind' | 'targetId' | 'verdict'>,
  visibility?: MilestoneVisibility,
): string | null {
  if (visibility === 'private_only' || evidence.targetKind === 'paper_activity') return activityHref(locale)
  if (evidence.targetKind === 'problem') {
    if (!validProblemId(evidence.targetId)) return null
    const section = evidence.verdict === 'disproved' ? '#disproofs' : evidence.verdict === 'proved' ? '#proofs' : ''
    return problemHref(locale, evidence.targetId) + section
  }
  return roundId.test(evidence.targetId) ? paperHref(locale, { id: evidence.targetId.toLowerCase() }) : null
}

// Reviewers and objectors stay anonymous on public pages, so their latest
// receipt opens the private activity view.
export function paperEvidenceHref(locale: Locale, evidence: PaperLatestEvidence): string | null {
  if (evidence.role === 'reviewer' || evidence.role === 'objector') return activityHref(locale)
  return honorEvidenceHref(locale, { targetKind: evidence.targetKind, targetId: evidence.roundId })
}
export type AccountHonorsResult =
  | { status: 'ok'; honors: AccountHonors }
  | { status: 'signed_out' }
  | { status: 'changed' }
  | { status: 'error' }

export async function readAccountHonors(signal?: AbortSignal, expectedSubject?: string): Promise<AccountHonorsResult> {
  try {
    const response = await fetch('/api/v1/account/honors', {
      credentials: 'same-origin', cache: 'no-store', signal,
      headers: { Accept: 'application/json', ...(expectedSubject === undefined ? {} : expectedSubjectHeader(expectedSubject)) },
    })
    if (response.status === 401) return { status: 'signed_out' }
    if (response.status === 409) return { status: 'changed' }
    if (!response.ok) return { status: 'error' }
    const result = accountHonors.safeParse(await response.json())
    return result.success ? { status: 'ok', honors: result.data } : { status: 'error' }
  } catch {
    return { status: 'error' }
  }
}

const disclosureReceipt = z.object({
  id: z.uuidv4(),
  revision: z.number().int().positive(),
  area: z.string().min(1),
  reference: z.string().min(1),
  agents: z.array(z.object({ tool: z.string(), model: z.string(), role: z.string() })).min(1),
})

export type DisclosureReceipt = z.infer<typeof disclosureReceipt>

export async function readDisclosure(
  id: string, subject: string, signal?: AbortSignal, request: typeof fetch = fetch,
): Promise<DisclosureReceipt> {
  const response = await request('/api/v1/account/agent-disclosures/' + z.uuidv4().parse(id), {
    method: 'GET',
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject) },
    credentials: 'same-origin', cache: 'no-store', signal,
  })
  if (!response.ok) throw new Error((await response.json().catch(() => null))?.error ?? String(response.status))
  const receipt = disclosureReceipt.parse(await response.json())
  if (receipt.id !== id) throw new Error('unexpected_receipt')
  return receipt
}


const consentPath = '/api/v1/account/research-consent'
const decision = z.strictObject({
  revision: z.int().positive(),
  termsVersion: z.string().min(1),
  termsDigest: z.string().regex(/^[a-zA-Z0-9_-]{43}$/),
  scopes: z.array(z.enum(researchScopes)).max(researchScopes.length),
  changedAt: z.int().positive(),
})
const consent = decision.extend({
  revision: z.int().nonnegative(),
  termsVersion: z.literal(agreement.version),
  changedAt: z.int().positive().nullable(),
  history: z.array(decision),
}).refine(value => {
  const last = value.history.at(-1)
  if (value.scopes.length && !validResearchScopes(value.scopes)) return false
  if (value.revision !== value.history.length) return false
  if (!last) return value.changedAt === null && !value.scopes.length
  if (last.revision !== value.revision || last.changedAt !== value.changedAt) return false
  if (last.termsVersion !== value.termsVersion || last.termsDigest !== value.termsDigest) return !value.scopes.length
  return JSON.stringify(value.scopes) === JSON.stringify(last.scopes)
})
export type ResearchDecision = z.infer<typeof consent>

export async function readResearchConsent(
  subject: string, signal: AbortSignal, request: typeof fetch = fetch,
): Promise<ResearchDecision> {
  const value = await readAccountSample(consentPath, consent, subject, signal, request)
  signal.throwIfAborted()
  return value
}

export async function saveResearchConsent(
  subject: string, previous: ResearchDecision, scopes: ResearchScope[], signal: AbortSignal, request: typeof fetch = fetch,
): Promise<ResearchDecision> {
  const { revision, termsVersion, termsDigest } = previous
  const response = await request(consentPath, {
    method: 'PUT', credentials: 'same-origin', mode: 'same-origin', cache: 'no-store', signal,
    headers: { Accept: 'application/json', 'Content-Type': 'application/json', ...expectedSubjectHeader(subject) },
    body: JSON.stringify({ revision, termsVersion, termsDigest, scopes }),
  })
  if (!response.ok) throw new Error('unconfirmed')
  const receipt = consent.parse(await response.json())
  signal.throwIfAborted()
  if (receipt.revision !== revision + 1 || receipt.termsDigest !== termsDigest || receipt.termsVersion !== termsVersion
    || JSON.stringify(receipt.scopes) !== JSON.stringify(scopes)) throw new Error('unconfirmed')
  return receipt
}
