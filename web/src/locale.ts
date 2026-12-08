import { localeSource, permissionBookmark, restoreBookmark } from './browserPolicy.ts'
import { paperPath, parsePaperRoute } from './paperRoutes.ts'
import registry from '../../locales.json' with { type: 'json' }

export type Locale = string
export const { defaultLocale, locales } = registry
const eventTimeFormats = new Map<string, Intl.DateTimeFormat>()

export function formatEventTime(locale: Locale, value?: string | null) {
  if (typeof value !== 'string' || !/(?:Z|[+-]\d{2}:\d{2})$/.test(value)) return
  const instant = Date.parse(value)
  if (!Number.isFinite(instant)) return
  let formatter = eventTimeFormats.get(locale)
  if (!formatter) {
    formatter = new Intl.DateTimeFormat(locale, {
      year: 'numeric', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit', timeZoneName: 'short',
    })
    eventTimeFormats.set(locale, formatter)
  }
  return formatter.format(instant)
}

export const portalPages = ['home', 'problems', 'papers', 'leaderboard', 'story', 'account', 'account/agent-activity', 'admin', 'permission-guide'] as const
export type Page = typeof portalPages[number]
export const agentQuickstartId = 'agent-quickstart'

export function pageHref(locale: Locale, page: Page): string {
  return '/' + locale + '/' + (page === 'home' ? '' : page)
}

function pageAt(path: string) {
  if (!path) return 'home'
  if (path.startsWith('problems/')) return 'problems'
  if (path.startsWith('papers/')) return 'papers'
  return portalPages.find(page => page !== 'home' && page === path)
}

export function isPortalPath(pathname: string): boolean {
  const [code, ...segments] = pathname.slice(1).split('/')
  return locales.some(locale => locale.code === code) && pageAt(segments.join('/').replace(/\/$/, '')) !== undefined
}

export function resolveRoute(url: URL, saved: string | null, languages = registry) {
  const segments = url.pathname.slice(1).split('/')
  const explicit = languages.locales.find(item => item.code === segments[0])
  if (explicit) segments.shift()
  const remembered = languages.locales.find(item => item.code === saved)
  const source = localeSource(Boolean(explicit), Boolean(remembered))
  const locale = source === 'url' ? explicit!.code : source === 'saved' ? remembered!.code : languages.defaultLocale
  let path = segments.join('/').replace(/\/$/, '')
  let hash = url.hash
  let search = url.search
  const fragmentRoute = !path && Boolean(hash) && hash !== '#' + agentQuickstartId
  if (fragmentRoute) {
    // Previously published bookmarks stored the route in the fragment on the locale home.
    const [oldPath, filters] = hash.slice(1).split('?', 2)
    const eligible = Boolean(oldPath) && (filters === undefined || oldPath === 'problems')
    const known = Boolean(pageAt(oldPath))
    const canonical = eligible && known && new URL('/' + oldPath, url).pathname === '/' + oldPath
    if (restoreBookmark(eligible, known, canonical)) {
      path = oldPath
      if (filters) search += (search ? '&' : '?') + filters
    }
    hash = ''
  }
  if (permissionBookmark(path === 'admin', hash === '#permission-guide')) {
    path = 'permission-guide'
    hash = ''
  }
  const page = fragmentRoute && !path ? undefined : pageAt(path)
  if (page === 'papers') {
    const paper = parsePaperRoute(path, search)
    const suffix = (paper ? paperPath(paper) : '/papers/unavailable') + hash
    return { locale, page, suffix, paper }
  }
  const suffix = '/' + (page ? path : 'problems') + search + (page ? hash : '')
  return { locale, page: page ?? 'problems', suffix }
}

export function languageLocation(url: URL, locale: Locale): string {
  return '/' + locale + resolveRoute(url, null).suffix
}

export const navigationEvent = 'chrono-portal-navigate'

export function navigateTo(href: string) {
  if (href === location.pathname + location.search + location.hash) return
  history.pushState(null, '', href)
  window.dispatchEvent(new Event(navigationEvent))
}
