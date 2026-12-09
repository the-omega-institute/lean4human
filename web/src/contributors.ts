import { z } from 'zod'
import { decimalId, honorCategory, validFormFlag, proofProblemId, proofTotals, proofVerdict, publicProofAuthor, receiptTime } from './leaderboard.ts'
import type { Locale } from './locale.ts'
import { validInscription, validLiterature, type Literature, type ProofInscription } from './problems.ts'

type ContributorInscription = ProofInscription & { pullRequestCreatedAt?: string }

const commitLink = /^(https:\/\/github\.com\/[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+)\/commit\//
const inscription = z.custom<ContributorInscription>(value => {
  if (!value || typeof value !== 'object') return false
  const proof = value as ContributorInscription
  if (!validInscription(proof, proof.verdict) || !receiptTime.safeParse(proof.verifiedAt).success
    || (proof.pullRequestCreatedAt !== undefined && !receiptTime.safeParse(proof.pullRequestCreatedAt).success)
    || (proof.author !== null && !publicProofAuthor.safeParse(proof.author).success)) return false

  const repository = commitLink.exec(proof.commitUrl)?.[1]
  return repository !== undefined && proof.commitUrl === repository + '/commit/' + proof.proofSha
    && (proof.pullRequestUrl === null || (decimalId.safeParse(proof.pullRequestNumber).success
      && proof.pullRequestUrl === repository + '/pull/' + proof.pullRequestNumber))
    && (proof.runUrl === null || (decimalId.safeParse(proof.runId).success
      && proof.runAttempt !== null && proof.runAttempt > 0
      && proof.runUrl === repository + '/actions/runs/' + proof.runId + '/attempts/' + proof.runAttempt))
})
const literature = z.custom<Literature>(value => {
  if (value === undefined || !validLiterature(value)) return false
  const record = value as Literature
  return (record.openAsOf === undefined || z.iso.date().safeParse(record.openAsOf).success)
    && record.contribution !== null
    && (record.contribution === undefined || typeof record.contribution.proofSha === 'string')
})
const contributorWork = z.object({
  problemId: proofProblemId,
  title: z.string(),
  status: proofVerdict,
  category: honorCategory,
  otherSourceForm: z.boolean().optional(),
  publishedAt: receiptTime.optional(),
  literature: literature.optional(),
  inscription,
}).refine(validFormFlag).refine(work => work.status === work.inscription.verdict)
const contributorProfile = publicProofAuthor.extend({
  summary: proofTotals,
  works: z.array(contributorWork),
  nextBefore: z.string().min(1).optional(),
})

export type ContributorWork = z.infer<typeof contributorWork>
export type PublicContributorProfile = z.infer<typeof contributorProfile>
export type ContributorProfileResult =
  | { status: 'ok'; profile: PublicContributorProfile }
  | { status: 'invalid' }
  | { status: 'not_found' }
  | { status: 'error' }

export async function readContributorProfile(
  githubId: string,
  { locale, before, limit, signal }: { locale?: Locale; before?: string; limit?: number; signal?: AbortSignal } = {},
): Promise<ContributorProfileResult> {
  const params = new URLSearchParams()
  if (locale !== undefined) params.set('locale', locale)
  if (before !== undefined) params.set('before', before)
  if (limit !== undefined) params.set('limit', String(limit))
  const search = params.toString()
  try {
    const response = await fetch('/api/v1/contributors/' + encodeURIComponent(githubId) + (search ? '?' + search : ''), {
      credentials: 'omit', cache: 'no-store', headers: { Accept: 'application/json' }, signal,
    })
    if (response.status === 400) return { status: 'invalid' }
    if (response.status === 404) return { status: 'not_found' }
    if (!response.ok) return { status: 'error' }
    const result = contributorProfile.safeParse(await response.json())
    return result.success && result.data.githubId === githubId
      ? { status: 'ok', profile: result.data } : { status: 'error' }
  } catch {
    return { status: 'error' }
  }
}
