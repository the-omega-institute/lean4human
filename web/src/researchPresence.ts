import { z } from 'zod'

const label = z.string().regex(/^[A-Za-z][A-Za-z0-9-]*$/)
const count = z.int().nonnegative()
const timestamp = z.iso.datetime({ offset: true })
const presence = z.strictObject({
  online: count,
  working: count,
  waiting: count,
  observedAt: timestamp,
  // Families use the first sample of the minute, independently of the current totals.
  familiesObservedAt: timestamp,
  listedFamilies: z.array(label).nonempty(),
  families: z.array(z.strictObject({ family: label, sessions: count.min(5).multipleOf(5) }))
    .refine(rows => new Set(rows.map(row => row.family)).size === rows.length),
}).refine(row => {
  const ids = new Set(row.listedFamilies.map(name => name.toLowerCase()))
  return row.online === row.working + row.waiting && ids.size === row.listedFamilies.length
    && row.families.every(group => ids.has(group.family))
})

export type ResearchPresence = z.infer<typeof presence>

export async function readResearchPresence(signal: AbortSignal, request = fetch): Promise<ResearchPresence> {
  const response = await request('/api/v1/research/presence', { signal, credentials: 'omit', cache: 'no-store' })
  if (!response.ok) throw new Error('research_presence_unavailable')
  return presence.parse(await response.json())
}
