import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, type ComponentProps } from 'react'
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { ArrowUpRight, Mail } from 'lucide-react'
import '@fontsource-variable/mona-sans/wght.css'
import '@fontsource-variable/geist/wght.css'
import '@fontsource-variable/inter/wght.css'
import '@fontsource-variable/inter-tight/wght.css'
import { ProblemsPage, useCatalogRequest } from './ProblemsPage'
import { catalogHref, problemRoute } from './problems'
import { LeaderboardPage } from './LeaderboardPage'
import { ResearchOrganizations } from './ResearchOrganizationPages'
import { PaperContributorPage } from './PaperContributors'
import { ContributorPage } from './ContributorPage'
import { HomePage } from './HomePage'
import { StoryPage } from './StoryPage'
import { AboutPage, liveHref } from './AboutPage'
import { BrandMark, DiscordMark, XMark } from './BrandMark'
import { LanguageSwitcher } from './LanguageSwitcher'
import { useAccountShell } from './useAccountShell'
import { requestSession } from './account'
import type { Portal } from './portalTools'
import { Assistant } from './Assistant'
import { isAppConfig } from './config'
import type { AppConfig } from './config'
import { isPortalPath, languageLocation, navigateTo, navigationEvent, pageHref, portalPages, resolveRoute, transparencyHref } from './locale'
import { contributionTermsHref, paperPath } from './paperRoutes'
import type { Locale, Page } from './locale'
import { messages } from './messages'
import './styles.css'
import './navigation.css'

const AgentActivityPage = lazy(() => import('./AgentActivityPage'))
const loadPapers = () => import('./PapersPage')

// Mount as soon as the chunk arrives. Waiting for Suspense to replace its
// fallback also delays the directory's first requests by up to 300 ms.
function PapersRoute(props: ComponentProps<typeof import('./PapersPage').default>) {
  const { result } = useCatalogRequest(loadPapers)
  if (!result || 'error' in result) return <main className="shell" aria-busy={!result}>
    <h1>{messages(props.locale, 'shell').papers}</h1>
    {result && <button type="button" onClick={() => location.reload()}>{messages(props.locale, 'home').retry}</button>}
  </main>
  const PapersPage = result.data.default
  // A late session response must not restart the anonymous landing page.
  const directory = props.route && paperPath(props.route) === '/papers'
  const subject = directory ? null : props.account.session?.user?.subject ?? null
  return <PapersPage key={JSON.stringify([subject, props.route?.draft ? 'draft' : props.locale])} {...props} />
}

const languageKey = 'chrono-app:language'
const contactEmail = 'contact@lean4human.org'

function readRoute() {
  let saved: string | null = null
  try { saved = localStorage.getItem(languageKey) } catch { /* Explicit language URLs also work without storage. */ }
  const url = new URL(location.href)
  const route = resolveRoute(url, saved)
  const target = '/' + route.locale + route.suffix
  if (new URL(target, url).href !== url.href) history.replaceState(history.state, '', target)
  document.documentElement.lang = route.locale
  return route
}

function Application() {
  const [route, setRoute] = useState(readRoute)
  const { page, locale, contributorId, organizationId } = route
  const [base, setBase] = useState<AppConfig | null>(null)
  const t = messages(locale, 'shell')
  const organizations = messages(locale, 'organizations')
  const atOrganizations = page === 'research-organizations' || page === 'research-organizations/leaderboard' || page === 'research-organization'
  const showService = Boolean(base && (base.agentService || location.protocol === 'https:'))
  const shell = useAccountShell(page, locale, base, showService)
  const { account, serviceChat, subject } = shell
  const title = shell.title ?? (page === 'story' ? messages(locale, 'story').title
    : page === 'contributor' ? messages(locale, 'leaderboard').contributorTitle
    : page === 'paper-contributor' ? messages(locale, 'leaderboard').paperProfile
    : page === 'research-organizations' ? organizations.directory
    : page === 'research-organizations/leaderboard' ? organizations.board
    : page === 'research-organization' ? organizations.organization
    : page === 'account/agent-activity' ? messages(locale, 'account').activityTitle : t[page])
  // Each contributor profile is its own destination for heading focus.
  const profile = page === 'contributor' || page === 'paper-contributor' || page === 'research-organization'
  const destination = profile ? page + ':' + (contributorId ?? organizationId ?? '') : page
  const previousDestination = useRef(destination)

  useEffect(() => {
    let previousPath = location.pathname
    function changed() {
      const route = readRoute()
      setRoute(route)
      const updatingFilters = location.pathname === previousPath && route.page === 'problems'
      if (!location.hash && !updatingFilters) window.scrollTo(0, 0)
      previousPath = location.pathname
    }
    window.addEventListener('popstate', changed)
    window.addEventListener('hashchange', changed)
    window.addEventListener(navigationEvent, changed)
    return () => {
      window.removeEventListener('popstate', changed)
      window.removeEventListener('hashchange', changed)
      window.removeEventListener(navigationEvent, changed)
    }
  }, [])

  useEffect(() => {
    document.title = title + ' · ' + (base?.name ?? 'Lean4Human')
  }, [title, base?.name])

  useEffect(() => {
    if (previousDestination.current !== destination && (page === 'leaderboard' || atOrganizations || page === 'story' || page === 'about' || profile) && !location.hash) {
      document.getElementById(page + '-heading')?.focus({ preventScroll: true })
    }
    previousDestination.current = destination
  }, [page, destination, profile, atOrganizations])

  useEffect(() => {
    const request = new AbortController()
    async function load() {
      try {
        const response = await fetch('/api/app', { signal: request.signal, headers: { Accept: 'application/json' } })
        if (!response.ok) return
        const config: unknown = await response.json()
        if (!request.signal.aborted && isAppConfig(config)) setBase(config)
      } catch { /* Catalog and account pages also work when configuration is unavailable. */ }
    }
    void load()
    return () => request.abort()
  }, [])

  function selectLanguage(next: Locale) {
    try { localStorage.setItem(languageKey, next) } catch { /* Language URLs work without storage. */ }
    if (locale === next) return
    const url = new URL(location.href)
    const route = problemRoute(url)
    navigateTo(page === 'problems' && !route.rawIdentifier && !route.invalidTags
      ? catalogHref(next, route.filters) + url.hash : languageLocation(url, next))
  }

  function navigate(page: Page) {
    navigateTo(pageHref(locale, page))
  }

  const portal: Portal | null = base?.assistant ? {
    page, locale, base,
    navigate: next => flushSync(() => navigate(next)),
    language: next => flushSync(() => selectLanguage(next)),
    account: (signal, expected) => requestSession('session', signal, fetch, expected),
    signIn: () => {
      flushSync(() => navigate('account'))
      const link = document.getElementById('nyxid-sign-in')
      link?.focus()
      return Boolean(link)
    },
    logout: account.logout,
  } : null
  const theme = base?.theme ?? 'nyx'
  useLayoutEffect(() => { document.documentElement.dataset.theme = theme }, [theme])

  const contacts = <nav className="contact-links" aria-label={t.contact}>
    <a className={page === 'about' ? 'primary-button' : undefined}
      href="https://discord.gg/az8cgXh7SX" target="_blank" rel="noreferrer" aria-describedby="new-tab">
      <DiscordMark />{t.joinDiscord}
    </a>
    <a href="https://x.com/lean4human" target="_blank" rel="noreferrer" aria-describedby="new-tab">
      <XMark /><span className="visually-hidden">{t.followX} </span><span translate="no">@lean4human</span>
    </a>
    <a id="contact-email" href={'mailto:' + contactEmail} translate="no"><Mail size={18} aria-hidden="true" />{contactEmail}</a>
  </nav>

  return <div className="site" onClick={event => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
    const link = event.target instanceof Element ? event.target.closest('a[href]') : null
    if (!(link instanceof HTMLAnchorElement) || link.hasAttribute('download') || (link.target && link.target !== '_self')) return
    if (link.origin !== location.origin || !isPortalPath(link.pathname)) return
    // Let the browser scroll to same-document anchors and preserve native link gestures.
    if (link.hash && link.pathname === location.pathname && link.search === location.search) return
    event.preventDefault()
    navigateTo(link.pathname + link.search + link.hash)
  }}>
    <span hidden id="new-tab">{t.newTab}</span>
    <header className="topbar portal-header"><div className="topbar-inner">
      <a className="portal-brand" href={pageHref(locale, 'home')} aria-label={t.brand}>
        <BrandMark />Lean4Human
      </a>
      <nav className={page === 'home' ? 'main-nav home-nav' : 'main-nav'} aria-label={t.nav}>
        {portalPages.filter(id => id === 'home' || id === 'problems' || id === 'papers' || id === 'leaderboard').map(id =>
          <a key={id} aria-current={page === id ? 'page' : undefined} href={pageHref(locale, id)}>{t[id]}</a>)}
        <a aria-current={atOrganizations ? 'page' : undefined} href={pageHref(locale, 'research-organizations')}>{organizations.nav}</a>
        <a aria-current={page === 'story' ? 'page' : undefined} href={pageHref(locale, 'story')}>{t.story}</a>
        {page === 'home' && <a href={liveHref} target="_blank" rel="noreferrer" aria-describedby="new-tab">
          {t.civilization} <ArrowUpRight size={12} aria-hidden="true" />
        </a>}
      </nav>
      <div className="portal-tools" key={page + location.hash}>
        <LanguageSwitcher locale={locale} label={t.language} onSelect={selectLanguage} />
        {shell.menu}
      </div>
    </div></header>
    {page === 'home' ? <HomePage locale={locale} account={account} />
      : page === 'problems' ? <ProblemsPage account={account} locale={locale} url={new URL(location.href)} />
      : page === 'papers' ? <PapersRoute locale={locale} account={account} route={route.paper} hash={location.hash} />
      : page === 'account/agent-activity' ? <Suspense fallback={<main className="shell" aria-busy="true"><h1>{title}</h1></main>}>
        <AgentActivityPage locale={locale} account={account} navigation={shell.navigation} /></Suspense>
      : page === 'leaderboard' ? <LeaderboardPage locale={locale} subject={account.confirmedSubject} />
      : atOrganizations ? <ResearchOrganizations key={destination} locale={locale} id={organizationId} ranking={page === 'research-organizations/leaderboard'} search={location.search} />
      : page === 'paper-contributor' ? <PaperContributorPage key={contributorId} locale={locale} alias={contributorId ?? ''} />
      : page === 'contributor' ? <ContributorPage key={JSON.stringify([contributorId, locale])} locale={locale} contributorId={contributorId} />
      : page === 'story' ? <StoryPage locale={locale} />
      : page === 'about' ? <AboutPage locale={locale} contacts={contacts} />
      : shell.content}
    <footer className="footer">
      <div>
        <p className="footer-brand">
          <BrandMark size={22} className="footer-mark" /><span translate="no">Lean4Human</span><small>{t.tagline}</small>
        </p>
        {page !== 'about' && contacts}
      </div>
      <nav className="footer-links" aria-label={t.footerNav}>
        <div>
          {(['about', 'story', 'problems', 'papers', 'leaderboard'] as const).map(id =>
            <a key={id} aria-current={page === id ? 'page' : undefined} href={pageHref(locale, id)}>{t[id]}</a>)}
        </div>
        <div>
          <a href={contributionTermsHref(locale)}>{t.contributionTerms}</a>
          <a href={transparencyHref(location.hostname)} target="_blank" rel="noreferrer" aria-describedby="new-tab">
            {t.transparency} <ArrowUpRight size={13} aria-hidden="true" />
          </a>
          <a href={import.meta.env.VITE_SOURCE_URL} target="_blank" rel="noreferrer" aria-describedby="new-tab">
            {t.source} <ArrowUpRight size={13} aria-hidden="true" />
          </a>
        </div>
      </nav>
    </footer>
    {portal && (account.session || account.error) && <Assistant portal={portal}
      key={JSON.stringify([subject, serviceChat])} subject={subject} service={serviceChat ? base?.agentService : undefined} />}
  </div>
}

createRoot(document.getElementById('root')!).render(<Application />)
