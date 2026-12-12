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
