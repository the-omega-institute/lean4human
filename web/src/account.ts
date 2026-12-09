import type { Locale } from './locale.ts'
import { validProblemId } from './problems.ts'

import type { AgentService } from './config'

export function cliServicePrompt(copy: Record<string, string>, origin: string, service?: AgentService, personalPapers = false): string | null {
  if (new URL(origin).protocol !== 'https:') return null
  const values: Record<string, string> = { origin, id: service?.id ?? '', slug: service?.catalogSlug ?? '' }
  const steps = [copy.cliStart]
  if (service) steps.push(service.catalogSlug ? copy.cliCatalog : copy.cliShared, copy.cliVerify)
  if (!service?.catalogSlug) {
    steps.push(copy.cliPublic, copy.cliPublicAdd,
      'nyxid service add --custom --terminal --slug "$PUBLIC_SLUG" --label "{origin} (public)" --auth-method none --endpoint-url "{origin}" --openapi-spec-url "{origin}/api/nyxid/openapi.json" --output json',
      copy.cliPublicVerify)
    if (personalPapers && service) steps.push(copy.cliPaperIdentity, copy.cliPaperVerify)
  }
  return steps.join('\n\n').replace(/\{(origin|id|slug)\}/g, (_, name: string) => values[name])
}

export type BrowserSession = {
  enabled: boolean
  hostedNyxID?: boolean
  user: { subject: string; name: string | null } | null
}

type BrowserAccountState = {
  session: BrowserSession | null
  displayIdentity?: string
}

export function updateBrowserAccount(
  previous: BrowserAccountState, result: BrowserSession | 'unavailable' | 'changed',
): BrowserAccountState {
  if (result === 'unavailable') return { ...previous, session: null }
  if (result === 'changed') return { session: null }
  return {
    session: result,
    displayIdentity: result.user?.name?.trim() || result.user?.subject,
  }
}

export const accountChannelName = 'chrono-app:account'

export function expectedSubjectHeader(subject: string) {
  return { 'X-Chrono-Expected-Subject': encodeURIComponent(subject) }
}

export function signInHref(locale: string, returnTo?: 'agent-activity'): string {
  const params = new URLSearchParams({ lang: locale })
  if (returnTo) params.set('returnTo', returnTo)
  return '/api/auth/nyxid/login?' + params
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

export type GitHubAccountStatus = {
  enabled: boolean
  identity: { githubId: string; login: string } | null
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
export function requestGitHubAccount(action: 'unlink', subject: string, options?: GitHubAccountOptions): Promise<void>
export async function requestGitHubAccount(
  action: 'status' | 'start' | 'unlink', subject: string, { signal, locale, request = fetch }: GitHubAccountOptions = {},
): Promise<GitHubAccountStatus | string | void> {
  const endpoint = action === 'start' ? 'start?' + new URLSearchParams({ lang: locale ?? '' }) : 'identity'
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
    throw new Error('The GitHub account API returned HTTP ' + response.status + '.')
  }
  if (action === 'unlink') {
    if (response.status !== 204) throw new Error('GitHub unlinking was not confirmed.')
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
  if (typeof data?.enabled !== 'boolean') throw new Error('Unexpected GitHub account response.')
  if (data.identity === null) return { enabled: data.enabled, identity: null }
  const { githubId, login } = data.identity ?? {}
  if (typeof githubId !== 'string' || !/^[1-9][0-9]*$/.test(githubId) || typeof login !== 'string' || !login) {
    throw new Error('Unexpected GitHub identity.')
  }
  return { enabled: data.enabled, identity: { githubId, login } }
}

type Contribution = {
  problemId: string
  problemTitle: string
  firstAccepted?: boolean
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
  contributions: Contribution[]
  nextCursor: string | null
}

const decimalId = /^[1-9][0-9]{0,19}$/
const githubRun = /^https:\/\/github\.com\/[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+\/actions\/runs\/[1-9][0-9]*\/attempts\/[1-9][0-9]*$/

function isContribution(row: Partial<Contribution> | null): row is Contribution {
  if (!row ||
      typeof row.problemId !== 'string' || !validProblemId(row.problemId) ||
      typeof row.problemTitle !== 'string' || !row.problemTitle ||
      (row.firstAccepted !== undefined && typeof row.firstAccepted !== 'boolean') ||
      typeof row.repositoryId !== 'string' || !decimalId.test(row.repositoryId) ||
      typeof row.pullRequestNumber !== 'string' || !decimalId.test(row.pullRequestNumber) ||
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
