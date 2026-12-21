import { z } from 'zod'
import { expectedSubjectHeader, orcidReward, submissionQuota } from './account.ts'
import { decimalId, publicProofAuthor } from './leaderboard.ts'
export const claimFields = ['roles', 'groups', 'permissions'] as const
export type ClaimField = typeof claimFields[number]
export type FieldConditions = Partial<Record<ClaimField, string[]>>
export type ProxyCondition = FieldConditions | { claim: ClaimField; value: string } | { anyOf: FieldConditions[] }

export function conditionBranches(condition?: ProxyCondition | null): FieldConditions[] {
  if (!condition) return []
  if ('claim' in condition) return [{ [condition.claim]: [condition.value] }]
  if ('anyOf' in condition) return condition.anyOf
  return [condition]
}

export function validClaimValue(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0 && value === value.trim() &&
    !/[\p{Cc}\p{Cs}]/u.test(value) && new TextEncoder().encode(value).length <= 256
}

export function validServiceAccountSubject(value: unknown): value is string {
  return typeof value === 'string' && value.length === 36 &&
    /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value)
}

export const accountRuleLists = ['serviceAccountSubjects', 'verifiedServiceAccountSubjects'] as const
export type AccountRuleList = typeof accountRuleLists[number]

export function sameMembers(left: string[], right: string[]): boolean {
  return left.length === right.length && left.every(subject => right.includes(subject))
}

const officialSettings = z.object({
  revision: z.number().int().nonnegative(),
  officialIds: z.array(decimalId),
  candidates: z.array(publicProofAuthor),
}).refine(({ officialIds, candidates }) => {
  const authors = new Set(candidates.map(author => author.githubId))
  return authors.size === candidates.length && new Set(officialIds).size === officialIds.length
})
export type OfficialLeaderboardSettings = z.infer<typeof officialSettings>
export type OfficialLeaderboardChange = Pick<OfficialLeaderboardSettings, 'revision' | 'officialIds'>

export async function requestOfficialLeaderboardSettings(
  subject: string, signal: AbortSignal, change?: OfficialLeaderboardChange, request: typeof fetch = fetch,
): Promise<OfficialLeaderboardSettings> {
  const response = await request('/api/v1/admin/leaderboard/settings', {
    signal, credentials: 'same-origin', cache: 'no-store', method: change ? 'PUT' : 'GET',
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject),
      ...(change && { 'Content-Type': 'application/json' }) },
    body: change && JSON.stringify({ revision: change.revision, officialIds: change.officialIds }),
  })
  if (!response.ok) {
    if (response.status === 409) {
      const data = await response.json().catch(() => null)
      if (data?.error === 'leaderboard_settings_conflict') throw new Error('officialSettingsConflict')
      if (data?.error === 'account_changed') throw new Error('accountChanged')
    }
    const status: Record<number, string> = { 400: 'invalidOfficialIds', 401: 'signInRequired', 403: 'denied' }
    throw new Error(status[response.status] ?? 'officialSettingsUnavailable')
  }
  const parsed = officialSettings.safeParse(await response.json())
  signal.throwIfAborted()
  if (!parsed.success || (change && (parsed.data.revision <= change.revision ||
    !sameMembers(parsed.data.officialIds, change.officialIds)))) throw new Error('officialSettingsUnavailable')
  return parsed.data
}

export type PermissionAction = {
  id: string
  defaultRoles: string[]
  roles: string[]
  defaultAgentRoles: string[]
  agentRoles: string[]
  agentRolesOverridden: boolean
  supportsProxyCondition?: boolean
  proxyCondition?: ProxyCondition | null
  serviceAccountScope: string
  serviceAccountSubjects: string[]
  verifiedServiceAccountSubjects?: string[]
  overridden: boolean
}

export type PermissionPolicy = {
  organizationId: string
  subject: string
  currentRole: string
  roles: string[]
  revision: number
  actions: PermissionAction[]
}

export type PermissionChange = {
  organizationId: string
  revision: number
  action: string
  roles?: string[] | null
  agentRoles?: string[] | null
  proxyCondition?: ProxyCondition | null
  serviceAccountSubjects?: string[]
  verifiedServiceAccountSubjects?: string[]
}

const roleList = (value: unknown): value is string[] =>
  Array.isArray(value) && new Set(value).size === value.length && value.every(role => typeof role === 'string' && role.length > 0)

function validFields(fields: unknown): boolean {
  if (!fields || typeof fields !== 'object' || Array.isArray(fields)) return false
  const entries = Object.entries(fields)
  return entries.length > 0 && entries.every(([field, values]) =>
    claimFields.some(key => key === field) && Array.isArray(values) && values.length > 0 &&
    values.every(validClaimValue))
}

function validProxyPolicy(action: PermissionAction): boolean {
  if (action.supportsProxyCondition === undefined) return action.proxyCondition === undefined
  if (typeof action.supportsProxyCondition !== 'boolean') return false
  if (action.proxyCondition === null) return true
  const condition = action.proxyCondition
  if (!action.supportsProxyCondition || !condition || typeof condition !== 'object' || Array.isArray(condition)) return false
  const entries = Object.entries(condition)
  if ('claim' in condition) {
    return entries.length === 2 && claimFields.includes(condition.claim) && validClaimValue(condition.value)
  }
  if ('anyOf' in condition) {
    return entries.length === 1 && Array.isArray(condition.anyOf) &&
      condition.anyOf.length > 0 && condition.anyOf.every(validFields)
  }
  return validFields(condition)
}

function validServiceAccountPolicy(action: PermissionAction): boolean {
  const accounts = action.serviceAccountSubjects
  const scope = action.serviceAccountScope
  const candidates = action.verifiedServiceAccountSubjects
  const validIds = (ids: unknown) => Array.isArray(ids) && ids.every(validServiceAccountSubject) && new Set(ids).size === ids.length
  // OAuth scope-token uses printable ASCII except double quote and backslash (RFC 6749 §3.3).
  return typeof scope === 'string' && scope.length > 0 && !/[^!#-\[\]-~]/.test(scope) &&
    validIds(accounts) && (candidates === undefined || validIds(candidates))
}

export async function requestPermissions(
  subject: string, signal: AbortSignal, change?: PermissionChange, request: typeof fetch = fetch,
): Promise<PermissionPolicy> {
  const response = await request('/api/v1/admin/permissions', {
    signal, credentials: 'same-origin', cache: 'no-store',
    method: change ? 'PUT' : 'GET',
    headers: { Accept: 'application/json',
      ...(change && { 'Content-Type': 'application/json' }) },
    body: change && JSON.stringify({ ...change, subject }),
  })
  if (!response.ok) {
    if (response.status === 409) {
      const { error } = await response.json().catch(() => ({}))
      if (error === 'policy_conflict') throw new Error('conflict')
      if (error === 'account_changed') throw new Error('accountChanged')
    }
    const status: Record<number, string> = { 401: 'signInRequired', 403: 'denied', 404: 'unconfigured' }
    throw new Error(status[response.status] ?? (change ? 'saveFailed' : 'unavailable'))
  }
  const data = await response.json()
  if (data?.subject !== subject) throw new Error('accountChanged')
  if (typeof data.organizationId !== 'string' || !data.organizationId ||
      !roleList(data.roles) || !data.roles.includes(data.currentRole) ||
      !Number.isSafeInteger(data.revision) || data.revision < 0 ||
      !Array.isArray(data.actions) || !data.actions.every((a: PermissionAction | null) => a &&
        typeof a.id === 'string' && a.id && typeof a.overridden === 'boolean' &&
        typeof a.agentRolesOverridden === 'boolean' && roleList(a.agentRoles) && roleList(a.defaultAgentRoles) &&
        roleList(a.defaultRoles) && roleList(a.roles) && validProxyPolicy(a) && validServiceAccountPolicy(a) &&
        [...a.roles, ...a.defaultRoles, ...a.agentRoles, ...a.defaultAgentRoles].every(role => data.roles.includes(role)))) {
    throw new Error(change ? 'saveFailed' : 'unavailable')
  }
  if (change) {
    const saved = (data as PermissionPolicy).actions.find(action => action.id === change.action)
    if (!saved || data.organizationId !== change.organizationId) throw new Error('saveFailed')
    if (change.roles !== undefined && (saved.overridden !== (change.roles !== null) ||
        !sameMembers(saved.roles, change.roles ?? saved.defaultRoles))) throw new Error('saveFailed')
    if (change.agentRoles !== undefined && (saved.agentRolesOverridden !== (change.agentRoles !== null) ||
        !sameMembers(saved.agentRoles, change.agentRoles ?? saved.defaultAgentRoles))) throw new Error('saveFailed')
    for (const list of accountRuleLists) {
      const expected = change[list]
      const actual = saved?.[list]
      if (expected && (!actual || !sameMembers(expected, actual))) throw new Error('saveFailed')
    }
  }
  return data
}

export async function checkManagementAccess(
  subject: string, signal: AbortSignal, request: typeof fetch = fetch,
): Promise<boolean> {
  try {
    const policy = await requestPermissions(subject, signal, undefined, request)
    return !signal.aborted && policy.currentRole === 'admin'
  } catch {
    return false
  }
}

export type ClaimOptions = Record<ClaimField, string[]>

export async function requestClaimOptions(
  subject: string, organizationId: string, signal: AbortSignal, request: typeof fetch = fetch,
): Promise<ClaimOptions> {
  const response = await request('/api/v1/admin/permissions/claim-options', {
    signal, credentials: 'same-origin', cache: 'no-store',
    headers: { Accept: 'application/json' },
  })
  if (!response.ok) {
    const status: Record<number, string> = { 401: 'signInRequired', 403: 'denied', 404: 'unconfigured' }
    throw new Error(status[response.status] ?? 'optionsUnavailable')
  }
  const data = await response.json()
  if (data?.subject !== subject || data.organizationId !== organizationId) throw new Error('accountChanged')
  if (!claimFields.every(field => Array.isArray(data[field]) && data[field].every(validClaimValue))) {
    throw new Error('optionsUnavailable')
  }
  return { roles: data.roles, groups: data.groups, permissions: data.permissions }
}

export function siteClaimValues(actions: PermissionAction[], field: ClaimField, nyxid: string[]) {
  const saved = new Set<string>()
  for (const { proxyCondition } of actions) {
    for (const branch of conditionBranches(proxyCondition)) {
      for (const value of branch[field] ?? []) {
        if (!nyxid.includes(value)) saved.add(value)
      }
    }
  }
  return [...saved].sort()
}

const scalarSettings = { approvalThreshold: z.int32().positive(), orcidReward }
const paperSettings = z.object({ ...scalarSettings, submissionQuota })
const paperInputs = { ...scalarSettings, ...submissionQuota.shape }
export type PaperSettings = z.infer<typeof paperSettings>
export type PaperSettingChange =
  | { field: keyof typeof scalarSettings; value: number }
  | { field: 'submissionQuota'; value: PaperSettings['submissionQuota'] }

export function parsePaperSetting(field: keyof typeof paperInputs, draft: string) {
  if (!/^[0-9]+$/.test(draft)) return null
  const result = paperInputs[field].safeParse(Number(draft))
  return result.success ? result.data : null
}

export const quotaFields = ['base', 'creditsPerSlot', 'cap'] as const

export async function requestPaperSettings(subject: string, signal: AbortSignal, change?: PaperSettingChange, request: typeof fetch = fetch) {
  const update = change && { [change.field]: paperSettings.shape[change.field].parse(change.value) }
  const response = await request('/api/v1/admin/papers/settings', {
    method: update ? 'PUT' : 'GET', signal, credentials: 'same-origin', cache: 'no-store',
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject),
      ...(update ? { 'Content-Type': 'application/json' } : {}) },
    ...(update ? { body: JSON.stringify(update) } : {}),
  })
  if (!response.ok) throw new Error('paperSettingsUnavailable')
  const confirmed = paperSettings.parse(await response.json())
  if (change?.field === 'submissionQuota') {
    if (quotaFields.some(key => confirmed.submissionQuota[key] !== change.value[key])) throw new Error('paperSettingsUnavailable')
  } else if (change && confirmed[change.field] !== change.value) throw new Error('paperSettingsUnavailable')
  return confirmed
}
