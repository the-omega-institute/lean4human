import type { Locale } from './locale.ts'

export const dispositions = ['create', 'local', 'external', 'derived', 'uncertain'] as const
export type DispositionKind = typeof dispositions[number]

export type PaperRoute = {
  mine?: boolean
  id?: string
  commentId?: string
  disposition?: DispositionKind
}

export function paperPath({ mine, id, commentId, disposition }: PaperRoute): string {
  const parts = ['papers']
  if (mine) parts.push('mine')
  if (id) {
    parts.push(encodeURIComponent(id))
    if (commentId) parts.push('comments', encodeURIComponent(commentId))
    if (disposition) parts.push('disposition', disposition)
  }
  return '/' + parts.join('/')
}

export const paperHref = (locale: Locale, route: PaperRoute) => '/' + locale + paperPath(route)

export function parsePaperRoute(path: string, search: string): PaperRoute | null {
  // Only the original list path used query parameters to select a reading destination.
  const query = new URLSearchParams(path === 'papers' ? search : '')
  const match = /^papers(?:\/(mine))?(?:\/([^/]+)(?:\/comments\/([^/]+))?(?:\/disposition\/([^/]+))?)?$/.exec(path)
  if (!match) return null
  const mine = Boolean(match[1]) || query.get('view') === 'mine'
  let id = query.get('id')
  let commentId = query.get('comment') || undefined
  try {
    if (match[2]) id = decodeURIComponent(match[2])
    if (match[3]) commentId = decodeURIComponent(match[3])
  } catch { return null }
  if (!id) return { mine }
  // The API publishes ObjectIds for rounds and URL-safe base64 digests for corrections.
  if (!/^[\da-f]{24}$/i.test(id) || (commentId && !/^[A-Za-z0-9_-]+$/.test(commentId))) return null
  const requested = match[4] || query.get('disposition')
  return { mine, id: id.toLowerCase(), commentId, disposition: dispositions.find(kind => kind === requested) }
}
