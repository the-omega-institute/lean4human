import { z } from 'zod'
import { pdfDigest } from './paperTree.ts'
import { paperRequest } from './papers.ts'
import type { PaperRoute } from './paperRoutes.ts'

const base = '/api/v1/account/paper-nominations'
const sizeLimit = 12 * 1024 * 1024
const digest = z.string().regex(/^[0-9a-f]{64}$/)
const id = z.string().regex(/^[a-zA-Z0-9_-]+$/)
const seconds = z.int().nonnegative().max(8640000000000)
const nomination = z.object({
  id, status: z.enum(['nominated', 'preparing', 'submitted', 'expired']),
  doi: z.string().nullish(), sha256: digest.nullish(), size: z.int().nonnegative().nullish(),
  createdAt: seconds, expiresAt: seconds, claimUntil: seconds.nullish(),
  paperId: id.nullish(), claimId: id.nullish(), requestId: id.nullish(),
})
export const nominationPage = z.object({
  available: z.int(), active: z.int().nonnegative(),
  items: z.array(nomination), nextCursor: z.string().min(1).nullable(),
})
const pending = z.union([
  z.object({ requestId: z.uuidv4(), doi: z.string().min(1) }),
  z.object({ requestId: z.uuidv4(), sha256: digest, size: z.int().positive().max(sizeLimit) }),
])
export type Nomination = z.infer<typeof nomination>
export type NominationPage = z.infer<typeof nominationPage>
export type NominationView = NonNullable<PaperRoute['nominations']>
export type PendingNomination = z.infer<typeof pending>
type Upload = { file?: File; authorized: boolean }

export function canNominate(page?: Pick<NominationPage, 'active' | 'available'>) {
  return !!page && page.available >= 1 && page.active < 3
}

export async function listNominations(subject: string, view: NominationView, before?: string, signal?: AbortSignal) {
  const params = new URLSearchParams({ view })
  if (before) params.set('before', before)
  return nominationPage.parse(await paperRequest(base + '?' + params, subject, { signal }))
}

// Only the nominator's history carries requestId. A matching source alone could
// belong to an earlier, expired request.
export async function findNomination(subject: string, original: PendingNomination, signal?: AbortSignal) {
  const seen = new Set<string>()
  let before: string | undefined
  do {
    const page = await listNominations(subject, 'mine', before, signal)
    const receipt = page.items.find(row => row.requestId === original.requestId)
    if (receipt) return verifyReceipt(original, receipt)
    before = page.nextCursor ?? undefined
    if (before && seen.has(before)) throw new Error('unavailable')
    if (before) seen.add(before)
  } while (before)
}

function verifyReceipt(original: PendingNomination, item: Nomination) {
  const matches = 'doi' in original ? item.doi?.toLowerCase() === original.doi.toLowerCase()
    : item.sha256 === original.sha256 && (item.size == null || item.size === original.size)
  if (item.requestId !== original.requestId || !matches) throw new Error('nominationMismatch')
  return item
}

function checkedFile(upload?: Upload) {
  if (!upload?.file) throw new Error('nominationFile')
  if (!upload.authorized) throw new Error('nominationConsent')
  if (!upload.file.size || upload.file.size > sizeLimit) throw new Error('nominationSize')
  return upload.file
}

export async function prepareNomination(input: { doi: string } | Upload): Promise<PendingNomination> {
  const requestId = crypto.randomUUID()
  if ('doi' in input) {
    const raw = input.doi.trim()
    const doi = /^https?:\/\/(?:dx\.)?doi\.org\//i.test(raw)
      ? new URL(raw).pathname.slice(1) : raw.replace(/^doi:\s*/i, '')
    if (!/^10\.\d{4,9}\/[^\s?#\\]+$/.test(doi)) throw new Error('nominationDoi')
    const path = new URL('https://doi.org/' + doi).pathname.slice(1)
    if (path !== doi && /^[\x00-\x7f]+$/.test(doi)) throw new Error('nominationDoi')
    return { requestId, doi: path }
  }
  const file = checkedFile(input)
  return { requestId, sha256: await pdfDigest(file), size: file.size }
}

export async function sendNomination(subject: string, original: PendingNomination, upload?: Upload, signal?: AbortSignal) {
  const options = { signal, receipt: true, redirect: 'error' as const }
  if ('doi' in original) {
    const data = await paperRequest(base, subject, { ...options, method: 'POST', body: JSON.stringify(original) })
    return verifyReceipt(original, nomination.parse(data))
  }
  const file = checkedFile(upload)
  if (file.size !== original.size) throw new Error('pdfMismatch')
  await pdfDigest(file, original.sha256)
  const data = await paperRequest(base + '/pdf/' + original.requestId + '?authorized=true', subject,
    { ...options, method: 'PUT', body: file })
  return verifyReceipt(original, nomination.parse(data))
}

type Session = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>
const storageKey = (subject: string) => 'lean4human:nomination:' + subject

export function rememberPending(subject: string, original?: PendingNomination, storage?: Session) {
  try {
    const session = storage ?? sessionStorage
    if (original) session.setItem(storageKey(subject), JSON.stringify(original))
    else session.removeItem(storageKey(subject))
    return true
  } catch { return false }
}

export function readPending(subject: string, storage?: Session) {
  try {
    const value = (storage ?? sessionStorage).getItem(storageKey(subject))
    if (value) return pending.safeParse(JSON.parse(value)).data
  } catch { /* Private browsing can disable storage. Keep in-memory recovery. */ }
}

export function nominationError(error: unknown) {
  const status = error && typeof error === 'object' && 'status' in error ? Number(error.status) : 0
  const message = error instanceof Error ? error.message : ''
  if (message === 'paper_participation_restricted') return message
  if (status === 401 || status === 403 || message === 'account_changed') return 'nominationAccess'
  if (message === 'nomination_conflict' || message === 'nomination_limit') return message
  if (status === 413) return 'nominationSize'
  if (status === 400 || status === 415 || status === 422) return 'nominationInvalid'
  if (status === 429) return 'nominationBusy'
  if (['nominationDoi', 'nominationFile', 'nominationConsent', 'nominationSize',
    'nominationMismatch', 'pdfError', 'pdfMismatch'].includes(message)) return message
  return 'unavailable'
}
