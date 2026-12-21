import { z } from 'zod'
import { validGitHubId, type Locale } from './locale.ts'
import { validProblemId } from './problems.ts'
import { watchPublicSnapshot, type OpenSocket, type SnapshotState } from './liveSnapshots.ts'

export const decimalId = z.string().refine(validGitHubId)
export const proofProblemId = z.string().refine(validProblemId)
export const proofVerdict = z.enum(['proved', 'disproved'])
export const honorCategory = z.enum(['formalization', 'open-resolution', 'uncategorized'])
export const proofSha = z.string().regex(/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/)
export const receiptTime = z.iso.datetime({ offset: true })
export const publicProofAuthor = z.object({
  githubId: decimalId,
  login: z.string().refine(login => login.trim().length > 0),
})

const count = z.number().int().nonnegative()
const categoryCounts = {
  acceptedSolutions: count,
  formalizations: count,
  openResolutions: count,
  uncategorized: count,
  otherSourceForms: count.optional(),
}
function consistentCategories({ acceptedSolutions, formalizations, openResolutions, uncategorized, otherSourceForms }: {
  acceptedSolutions: number; formalizations: number; openResolutions: number; uncategorized: number; otherSourceForms?: number
}) {
  return (otherSourceForms === undefined || otherSourceForms <= uncategorized) && formalizations + openResolutions + uncategorized === acceptedSolutions
}

export function outsideBoardCounts({ uncategorized, otherSourceForms }: { uncategorized: number; otherSourceForms?: number }) {
  return otherSourceForms === undefined
    ? [['outsideBoards', uncategorized]] as const
    : [['otherSourceForms', otherSourceForms], ['uncategorized', uncategorized - otherSourceForms]] as const
}

export function validFormFlag(row: { category?: HonorCategory; otherSourceForm?: boolean }) {
  return row.otherSourceForm !== true || row.category === 'uncategorized'
}

export const proofTotals = z.object({ ...categoryCounts, proved: count, disproved: count })
  .refine(consistentCategories)
  .refine(totals => totals.proved + totals.disproved === totals.acceptedSolutions)

const proofIdentity = z.object({ problemId: proofProblemId, verdict: proofVerdict })
const representative = proofIdentity.extend({
  titleEn: z.string().optional(),
  titleZh: z.string().optional(),
  verifiedAt: receiptTime.optional(),
})
const leaderboardEntry = publicProofAuthor.extend({
  acceptedSolutions: count.positive(),
  formalizations: count,
  openResolutions: count,
  otherSourceForms: count.optional(),
  representative: representative.optional(),
}).refine(row => row.formalizations + row.openResolutions + (row.otherSourceForms ?? 0) <= row.acceptedSolutions)

const categoryEntry = publicProofAuthor.extend({
  count: count.positive(),
  // Older category rows can carry an unusable representative. Keep the rank in that case.
  representative: z.unknown().transform(value => proofIdentity.safeParse(value).success ? value : undefined)
    .pipe(representative.optional()).optional(),
}).transform(({ representative, ...entry }) => ({
  ...entry, ...(representative === undefined ? {} : { representative }),
}))
const recentHighlight = representative.extend({
  category: honorCategory,
  otherSourceForm: z.boolean().optional(),
  verifiedAt: receiptTime,
  proofSha,
  pullRequestNumber: decimalId,
  author: publicProofAuthor,
}).refine(validFormFlag)
const leaderboardTotals = z.object({ discoverers: count, ...categoryCounts }).refine(consistentCategories)
const leaderboard = z.object({
  updatedAt: receiptTime,
  entries: z.array(leaderboardEntry).optional(),
  officialEntries: z.array(leaderboardEntry).optional(),
  formalizations: z.array(categoryEntry),
  openResolutions: z.array(categoryEntry),
  recentHighlights: z.array(recentHighlight).optional(),
  totals: leaderboardTotals.optional(),
})

export type RepresentativeSolution = z.infer<typeof representative>
export type HonorCategory = z.infer<typeof honorCategory>
export type LeaderboardEntry = z.infer<typeof leaderboardEntry>
export type RecentHighlight = z.infer<typeof recentHighlight>
export type LeaderboardTotals = z.infer<typeof leaderboardTotals>
export type Leaderboard = z.infer<typeof leaderboard>
export type LeaderboardState = SnapshotState<Leaderboard>

export function representativeTitle(rep: RepresentativeSolution, locale: Locale): string {
  const titleEn = rep.titleEn?.trim()
  const titleZh = rep.titleZh?.trim()
  return (locale === 'zh' ? titleZh || titleEn : titleEn || titleZh) || rep.problemId
}

function parseSnapshot(value: unknown): Leaderboard {
  return leaderboard.parse(value)
}

export function watchLeaderboard(publish: (state: LeaderboardState) => void, request = fetch, open?: OpenSocket) {
  return watchPublicSnapshot('/api/v1/leaderboard', parseSnapshot, publish, request, open)
}
