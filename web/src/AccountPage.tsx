import { useCallback, useEffect, useState, type ReactNode } from 'react'
import { BookOpen, ArrowUpRight, Fingerprint, LogIn, LogOut, Network, RefreshCw, ShieldCheck } from 'lucide-react'
import { authNotice, cliServicePrompt, githubNotice, readZenodoSubmissions, signInHref, takeResearchLogin, type GitHubAccountStatus, type ZenodoBatch } from './account'
import { SkillInvocation } from './SkillInvocation'
import { AccountHonors } from './AccountHonors'
import { GitHubAccount } from './GitHubAccount'
import { OrcidAccount } from './OrcidAccount'
import { ResearchConsent } from './ResearchConsent'
import { AccountOrganization, AffiliationLink } from './ResearchOrganizationPages'
import type { AppConfig } from './config'
import type { BrowserAccount } from './useBrowserAccount'

import { messages, oauthSetupHref } from './messages'
import { agentQuickstartId, navigateTo, pageHref } from './locale'
import { archiveProgress, paperRecord, problemHref } from './problems'
import { PublicationHelp } from './PublicationHelp'
import type { AccountPage, Locale } from './locale'

function ZenodoSubmissions({ subject, locale }: { subject: string; locale: Locale }) {
  const [batches, setBatches] = useState<ZenodoBatch[]>([])
  useEffect(() => {
    const controller = new AbortController()
    void readZenodoSubmissions(subject, controller.signal).then(setBatches, () => {
      // Show this optional section only after the account has confirmed a nonempty list.
      if (!controller.signal.aborted) setBatches([])
    })
    return () => controller.abort()
  }, [subject])
  return <ZenodoSubmissionList locale={locale} batches={batches} />
}

export function ZenodoSubmissionList({ locale, batches }: { locale: Locale; batches: ZenodoBatch[] }) {
  if (!batches.length) return null
  const copy = messages(locale, 'account')
  return <section className="account-card" aria-labelledby="zenodo-heading">
    <h2 id="zenodo-heading" tabIndex={-1}><BookOpen aria-hidden="true" />{copy.zenodoTitle}</h2>
    <div className="account-body">
      {batches.map(batch => <div key={batch.batch}>
        <p>{copy['zenodo-' + batch.phase]}</p>
        <ul className="account-contribution-list">
          {batch.items.map(item => {
            const root = ['lean4human/', 'lean4human-staging/'].some(owner => item.repository === owner + item.problem)
              ? 'https://github.com/' + item.repository : undefined
            const record = paperRecord(item.recordOrigin ?? 'https://zenodo.org', item.doi, item.state)
            const issue = archiveProgress(item.state, item.executionStatus)
            return <li key={item.problem + ':' + item.commit}>
              <a className="account-proof-link" href={problemHref(locale, item.problem)}>
                <strong><bdi>{item.title}</bdi></strong>
                <code>{item.problem}</code>
              </a>
              <div className="account-contribution-links">
                <p>{copy['zenodo-' + item.state]}</p>
                {issue && <p>{copy['archive-' + issue]}</p>}
                {root && <a href={root + '/releases/tag/solution-paper-' + item.commit} rel="noreferrer">
                  {copy.publicationRelease} <code>{item.commit.slice(0, 10)}</code>
                </a>}
                {root && item.pull && <a href={root + '/pull/' + item.pull} rel="noreferrer">PR #{item.pull}</a>}
                {record && (!item.repository || item.repository === record.owner + '/' + item.problem) &&
                  <a href={record.url} rel="noreferrer">{record.test ? copy.publicationTestDoi : 'DOI'} {record.doi}</a>}
              </div>
            </li>
          })}
        </ul>
      </div>)}
      <p>{copy.publicationScope}</p>
      <PublicationHelp locale={locale} account />
    </div>
  </section>
}

// A bookmark can arrive before the session, configuration or honors response.
// Stop waiting as soon as the visitor starts interacting with the page.
function useAccountFocus(locale: Locale) {
  const hash = location.hash
  useEffect(() => {
    const heading = document.getElementById('account-heading')
    const main = heading?.closest('main')
    if (!heading || !main) return
    if (document.activeElement === document.body || hash) heading.focus({ preventScroll: true })
    if (!hash) return
    // Layout above the anchor can grow as each account request completes.
    // Keep the original destination visible only while it still has focus.
    const target = () => document.getElementById(hash.slice(1)) ?? document.getElementById('nyxid-sign-in')
    const events = ['keydown', 'pointerdown', 'wheel', 'touchstart']
    const observer = new MutationObserver(align)
    const resize = new ResizeObserver(align)
    function align() {
      const element = target()
      if (!element || !main?.contains(element)) return
      if (document.activeElement !== element) element.focus({ preventScroll: true })
      const rect = element.getBoundingClientRect()
      if (rect.top < 0 || rect.bottom > window.innerHeight) element.scrollIntoView({ block: 'start' })
    }
    function focusChanged(event: FocusEvent) {
      if (event.target !== target()) stop()
    }
    function stop() {
      observer.disconnect()
      resize.disconnect()
      document.removeEventListener('focusin', focusChanged)
      for (const event of events) document.removeEventListener(event, stop)
    }
    observer.observe(main, { childList: true, subtree: true })
    resize.observe(main)
    document.addEventListener('focusin', focusChanged)
    for (const event of events) document.addEventListener(event, stop)
    align()
    return stop
  }, [hash, locale])
}

export function Account({ page, title, navigation, config, locale, account, serviceChat, changeChat }: {
  page: Exclude<AccountPage, 'account/agent-activity'>; title: string; navigation: ReactNode
  config: AppConfig | null; locale: Locale; account: BrowserAccount; serviceChat: boolean; changeChat: () => void
}) {
  const copy = messages(locale, 'account')
  const displayName = config?.name || copy.appFallback
  const { session, leaving, error, confirmedSubject: subject } = account
  useAccountFocus(locale)
  const settings = page === 'account/settings'
  const contributions = page === 'account/contributions'
  const agent = page === 'account/agent' ? config?.agentService : undefined
  const personalPapers = Boolean(agent && session?.hostedNyxID)
  const prompt = page === 'account/agent' && config && cliServicePrompt(copy, location.origin, agent, personalPapers)
  const setupDescription = !agent?.catalogSlug ? (personalPapers ? copy.personalPaperDescription : copy.existingDescription)
    : session && !session.hostedNyxID ? copy.hostedSignInRequired
    : subject ? copy.addDescription : copy.signInForService
  const [notice, setNotice] = useState(() => authNotice(new URLSearchParams(location.search).get('auth')))
  const [githubOutcome, setGitHubOutcome] = useState(() => githubNotice(new URLSearchParams(location.search).get('github')))
  // The GitHub binding per subject. githubId is the last confirmed GitHub ID (null
  // when confirmed unlinked, undefined before the first confirmation); a different
  // confirmed ID bumps the revision, which makes the honors hub drop its summary and
  // read it again. identity is null while the GitHub card rechecks the binding, so a
  // cached login never pairs with freshly read honors. The hub takes the GitHub ID
  // for its profile link from its own honors read, and shares an honor only when
  // that ID matches this confirmed identity.
  const [github, setGitHub] = useState<{
    subject: string; githubId?: string | null; identity: GitHubAccountStatus['identity']; revision: number
  } | null>(null)
  const githubChanged = useCallback((subject: string, next: GitHubAccountStatus['identity'] | undefined) => {
    setGitHub(previous => {
      const current = previous?.subject === subject ? previous : { subject, identity: null, revision: 0 }
      // Rechecking: hide sharing at once, but keep the confirmed ID and revision so honors are not read again.
      if (next === undefined) return current.identity ? { ...current, identity: null } : current
      const githubId = next?.githubId ?? null
      if (current.githubId === githubId && current.identity?.login === next?.login) return current
      const revision = current.githubId !== undefined && current.githubId !== githubId ? current.revision + 1 : current.revision
      return { subject, githubId, identity: next, revision }
    })
  }, [])
  const binding = session?.user && github?.subject === session.user.subject ? github : null

  useEffect(() => {
    if (page !== 'account' || (!session && !error && !notice)) return
    if (takeResearchLogin() && subject && !notice && !location.search && !location.hash) {
      navigateTo(pageHref(locale, 'home') + '?research=confirm#' + agentQuickstartId)
    }
  }, [page, locale, session, error, notice, subject])

  useEffect(() => {
    const url = new URL(location.href)
    // The ORCID section captures the marker when the session first resolves.
    const clearOrcid = (session || error) && url.searchParams.has('orcid')
    if (url.searchParams.has('auth') || url.searchParams.has('github') || clearOrcid) {
      url.searchParams.delete('auth')
      url.searchParams.delete('github')
      if (clearOrcid) url.searchParams.delete('orcid')
      history.replaceState(history.state, '', url)
    }
  }, [session, error])

  async function logout() {
    if (!session?.user) return
    setNotice('')
    setGitHubOutcome('')
    try { await account.logout(session.user.subject); setNotice('signedOut') } catch { /* The session card shows the error. */ }
  }

  let identityDescription
  let sessionAction
  if (error) {
    identityDescription = <p role="alert">{copy[error]}</p>
    sessionAction = <button className="secondary-button" onClick={account.refresh}><RefreshCw size={15} aria-hidden="true" />{copy.check}</button>
  } else if (!session || account.checkingSession) {
    identityDescription = <p role="status">{copy.checking}</p>
  } else if (session.user) {
    identityDescription = <>
      <p>{copy.signedIn.replace('{appName}', () => displayName)}</p>
      <dl className="account-details">
        <dt>{copy.accountId}</dt><dd><code><bdi translate="no">{session.user.subject}</bdi></code></dd>
      </dl>
      {subject && <AffiliationLink locale={locale} />}
    </>
    sessionAction = <button disabled={leaving} className="secondary-button" onClick={logout}><LogOut size={15} aria-hidden="true" />{leaving ? copy.signingOut : copy.signOut}</button>
  } else if (session.enabled) {
    identityDescription = <p>{copy.signInDescription.replace('{appName}', () => displayName)}</p>
    sessionAction = <a className="primary-button" id="nyxid-sign-in" href={signInHref(locale)}><LogIn size={15} aria-hidden="true" />{copy.signIn}</a>
  } else {
    identityDescription = <p>{copy.disabled}</p>
    sessionAction = <a className="secondary-button" href={oauthSetupHref(locale)} target="_blank" rel="noreferrer">{copy.setup} <ArrowUpRight size={14} aria-hidden="true" /></a>
  }

  return <main className="shell account account-center">
    <header className="account-heading">
      <h1 id="account-heading" tabIndex={-1}>{title}</h1>
      {subject && !settings && page !== 'account/agent' && <p className="account-owner">
        <bdi translate="no">{account.displayIdentity}</bdi> · {copy.privateView}
      </p>}
    </header>
    {navigation}
    {notice && <p className="notice" role="status">{copy[notice]}</p>}
    {githubOutcome && <p className="notice" role="status">{copy[githubOutcome]}</p>}
    {(settings || !subject) && <section className="account-identity" aria-labelledby="browser-heading">
      <span className="identity-icon"><Fingerprint size={28} aria-hidden="true" /></span>
      <div className="identity-summary">
        <h2 id="browser-heading" tabIndex={-1}>{account.displayIdentity ? <bdi translate="no">{account.displayIdentity}</bdi> : copy.session}</h2>
        {identityDescription}
      </div>
      {sessionAction}
    </section>}
    {subject && (page === 'account' || contributions) && <AccountHonors key={subject} locale={locale}
      view={contributions ? 'contributions' : 'overview'} subject={subject}
      bindingRevision={binding?.revision ?? 0} githubIdentity={binding?.identity ?? null} verifySession={account.refresh} />}
    <div className="account-grid">
      {subject && (settings || contributions) && <GitHubAccount key={subject} locale={locale}
        subject={subject} contributions={contributions} onIdentity={githubChanged} refreshSession={account.refresh} />}
      {subject && contributions && <ZenodoSubmissions key={'zenodo-' + subject} subject={subject} locale={locale} />}
      {subject && settings && <ResearchConsent key={'research-' + subject} locale={locale} subject={subject} />}
      {subject && settings && <OrcidAccount key={'orcid-' + subject} locale={locale} subject={subject} refreshSession={account.refresh} />}
      {subject && (settings || page === 'account') && <AccountOrganization checkOnly={!settings}
        key={JSON.stringify([subject, binding?.revision ?? 0])} locale={locale} subject={subject} refreshSession={account.refresh} />}
      {(agent || prompt) && <section className="account-card" aria-labelledby="registration-heading">
        <h2 id="registration-heading" tabIndex={-1}><Network aria-hidden="true" />{copy.registration}</h2>
        <div className="account-body">
          {agent && <>
            <p>{setupDescription}</p>
            <div className="account-links">
              {agent.catalogSlug && session?.hostedNyxID && subject && <form action="/api/auth/nyxid/service" method="post">
                <input type="hidden" name="subject" value={subject} />
                <input type="hidden" name="lang" value={locale} />
                <button type="submit" className="primary-button">{copy.addService} <ArrowUpRight size={14} /></button>
              </form>}
              <a className="secondary-button" target="_blank" rel="noreferrer"
                href={'https://nyxid.ai/keys?' + new URLSearchParams({ tab: 'nyxid', action: 'setup-agent', ...(agent.catalogSlug || personalPapers ? {} : { service: agent.id }) })}>
                {copy.authorizeKey} <ArrowUpRight size={14} /></a>
            </div>
            {config?.assistant && session?.hostedNyxID && subject && <>
              <p>{agent.catalogSlug ? copy.chatDescription : copy.existingChatDescription}</p>
              <button className="secondary-button" onClick={changeChat}>{serviceChat ? copy.pageChat : copy.serviceChat}</button>
            </>}
          </>}
          {prompt && <details className="cli-prompt">
            <summary>{copy.cliTitle}</summary>
            <SkillInvocation locale={locale} prompt={{ skill: 'chrono-app-participate', goal: prompt }}
              label={copy.cliTitle} skillLabel={copy.cliSkill} />
          </details>}
        </div>
      </section>}
    </div>
    {(page === 'account' || page === 'account/agent' || settings) && <div className="account-support">
      {page === 'account' && account.canManagePermissions && <nav className="account-admin" aria-label={copy.management}>
        <a href={pageHref(locale, 'admin/papers')}>{messages(locale, 'adminPapers').title}</a>
        <a href={pageHref(locale, 'admin')}>{messages(locale, 'permissions').title}</a>
      </nav>}
      <a href={pageHref(locale, 'problems')}>{copy.catalog}</a>
      <a href={pageHref(locale, 'permission-guide')}>
        <ShieldCheck size={16} aria-hidden="true" /> {messages(locale, 'permissionGuide').title}
      </a>
    </div>}
  </main>
}
