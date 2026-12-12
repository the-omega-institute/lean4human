import { z } from 'zod'
import { expectedSubjectHeader } from './account.ts'

const count = z.number().int().nonnegative()
const time = z.iso.datetime({ offset: true })
const roundId = z.string().regex(/^[0-9a-f]{24}$/)
export const overviewSchema = z.object({
  subject: z.string(), observedAt: time, submittedWorks: count, totalRounds: count, statusCounts: z.record(z.string(), count),
  papers: z.array(z.object({
    id: roundId, title: z.string(), status: z.string(), pointCount: count,
    receiptCount: count.nullable(), submittedAt: time, publicDetail: z.boolean(),
    blockedReason: z.string().nullable(), blockedLocator: z.string().nullable(),
  })),
  nextCursor: roundId.nullable(),
})
export const presenceSchema = z.object({ activeAccounts: count, windowSeconds: z.number().int().positive(), observedAt: time })

const actorLoad = z.object({
  queuedAccounts: count, blockedAccounts: count, uncertainAccounts: count,
  busyWorkers: count, totalWorkers: count, pendingAccounts: count, accountLimit: count,
})
export const dispatchSchema = z.object({
  subject: z.string(), observedAt: time, page: z.number().int().positive(), pageSize: z.number().int().positive(),
  activeAgents: count, activeTasks: count, legacyInvitations: count, expiredTickets: count,
  actor: z.discriminatedUnion('state', [
    z.object({ state: z.literal('available'), leaseUntil: time, load: actorLoad }),
    z.object({ state: z.enum(['expired', 'unassigned', 'unreachable']), leaseUntil: time.nullable(), load: z.null() }),
  ]),
  tasks: z.array(z.object({
    roundId, title: z.string(), status: z.enum(['pending', 'adjudicating']), issuedAt: time.nullable(), expiresAt: time,
  })),
})

export function taskCountdown(observedAt: string, expiresAt: string, elapsedMs: number) {
  const seconds = Math.ceil((Date.parse(expiresAt) - Date.parse(observedAt) - elapsedMs) / 1000)
  if (seconds <= 0) return null
  return [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
    .map(value => String(value).padStart(2, '0')).join(':')
}

export function overviewQuery(status: string | null, before: string | null) {
  const query = new URLSearchParams()
  if (status) query.set('status', status)
  if (before) query.set('before', before)
  return query.size ? '?' + query : ''
}

export async function readAdminSample<T>(path: string, schema: z.ZodType<T>, subject: string, signal: AbortSignal, request: typeof fetch = fetch) {
  const response = await request(path, {
    credentials: 'same-origin', cache: 'no-store', signal,
    headers: { Accept: 'application/json', ...expectedSubjectHeader(subject) },
  })
  if (!response.ok) {
    const errors: Record<number, string> = { 401: 'signedOut', 403: 'denied', 409: 'accountChanged' }
    throw new Error(errors[response.status] ?? 'unavailable')
  }
  const data = schema.parse(await response.json())
  if (data && typeof data === 'object' && 'subject' in data && data.subject !== subject) throw new Error('accountChanged')
  return data
}
