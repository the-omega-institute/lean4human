import { useCallback, useEffect, useRef, useState } from 'react'
import { ChartNoAxesColumnIncreasing, Activity, BookOpen, ArrowLeft, ArrowUpRight, ArrowRight, Fingerprint, LogIn, LogOut, Network, RefreshCw, ShieldCheck } from 'lucide-react'
import { authNotice, cliServicePrompt, githubNotice, readZenodoSubmissions, signInHref, type GitHubAccountStatus, type ZenodoBatch } from './account'
import { SkillInvocation } from './SkillInvocation'
import { AccountHonors } from './AccountHonors'
import { GitHubAccount } from './GitHubAccount'
import { OrcidAccount } from './OrcidAccount'
import { AccountOrganization, AffiliationLink } from './ResearchOrganizationPages'
import type { AppConfig } from './config'
import type { BrowserAccount } from './useBrowserAccount'

import { messages, oauthSetupHref } from './messages'
import { pageHref } from './locale'
import { problemHref } from './problems'
import type { Locale } from './locale'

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
    <h2 id="zenodo-heading"><BookOpen aria-hidden="true" />{copy.zenodoTitle}</h2>
    <div className="account-body">
      {batches.map(batch => <div key={batch.batch}>
        <p>{copy['zenodo-' + batch.phase]}</p>
        <ul className="account-contribution-list">
          {batch.items.map(item => <li key={item.problem + ':' + item.commit}>
            <a className="account-proof-link" href={problemHref(locale, item.problem)}>
              <strong><bdi>{item.title}</bdi></strong>
              <code>{item.problem}</code>
            </a>
            <div className="account-contribution-links">
              <p>{copy['zenodo-' + item.state]}</p>
              {item.state === 'verified' && item.doi && <a href={'https://doi.org/' + item.doi} rel="noreferrer">DOI {item.doi}</a>}
            </div>
          </li>)}
        </ul>
      </div>)}
    </div>
  </section>
}

export function Account({ config, locale, account, serviceChat, changeChat }: {
  config: AppConfig | null; locale: Locale; account: BrowserAccount; serviceChat: boolean; changeChat: () => void
}) {
  const copy = messages(locale, 'account')
  const displayName = config?.name || copy.appFallback
  const agent = config?.agentService
  const personalPapers = Boolean(agent && account.session?.hostedNyxID)
  const prompt = config && cliServicePrompt(copy, location.origin, agent, personalPapers)
  const { session, leaving, error } = account
  // Keep an incoming affiliation link above the asynchronously expanding honors and GitHub sections.
  // Same-page anchor changes must not move or remount a draft.
  const [affiliationFirst] = useState(() => location.hash === '#research-affiliation')
  const pendingAnchor = useRef(location.hash)
  useEffect(() => {
    const anchor = pendingAnchor.current
    if (account.checkingSession || !session || !anchor) return
    pendingAnchor.current = ''
    if (location.hash !== anchor || (anchor !== '#research-affiliation' && anchor !== '#paper-preferences')) return
    const target = document.getElementById(session.user ? anchor.slice(1) : 'nyxid-sign-in')
    target?.focus({ preventScroll: true })
    target?.scrollIntoView({ block: 'center' })
  }, [session, account.checkingSession])
  const setupDescription = !agent?.catalogSlug ? (personalPapers ? copy.personalPaperDescription : copy.existingDescription)
    : session && !session.hostedNyxID ? copy.hostedSignInRequired
    : session?.user ? copy.addDescription : copy.signInForService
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
  } else if (!session) {
    identityDescription = <p role="status">{copy.checking}</p>
  } else if (session.user) {
    identityDescription = <>
      <p>{copy.signedIn.replace('{appName}', () => displayName)}</p>
      <dl className="account-details">
        <dt>{copy.accountId}</dt><dd><code><bdi translate="no">{session.user.subject}</bdi></code></dd>
      </dl>
      {account.confirmedSubject && !affiliationFirst && <AffiliationLink locale={locale} />}
    </>
    sessionAction = <button disabled={leaving} className="secondary-button" onClick={logout}><LogOut size={15} aria-hidden="true" />{leaving ? copy.signingOut : copy.signOut}</button>
  } else if (session.enabled) {
    identityDescription = <p>{copy.signInDescription.replace('{appName}', () => displayName)}</p>
    sessionAction = <a className="primary-button" id="nyxid-sign-in" href={signInHref(locale)}><LogIn size={15} aria-hidden="true" />{copy.signIn}</a>
  } else {
    identityDescription = <p>{copy.disabled}</p>
    sessionAction = <a className="secondary-button" href={oauthSetupHref(locale)} target="_blank" rel="noreferrer">{copy.setup} <ArrowUpRight size={14} aria-hidden="true" /></a>
  }

  const affiliation = session?.user && !error && !account.checkingSession && !leaving && <AccountOrganization
    key={JSON.stringify([session.user.subject, binding?.revision ?? 0])} locale={locale} subject={session.user.subject} refreshSession={account.refresh} />

  return <main className="shell account">
    <header className="account-heading">
      <a className="back-link" href={pageHref(locale, 'problems')}><ArrowLeft size={15} aria-hidden="true" /> {copy.catalog}</a>
      <h1 id="account-heading" tabIndex={-1}>{copy.title}</h1>
    </header>
    {notice && <p className="notice" role="status">{copy[notice]}</p>}
    {githubOutcome && <p className="notice" role="status">{copy[githubOutcome]}</p>}
    <section className="account-identity" aria-labelledby="browser-heading">
      <span className="identity-icon"><Fingerprint size={28} aria-hidden="true" /></span>
      <div className="identity-summary">
        <h2 id="browser-heading">{account.displayIdentity ? <bdi translate="no">{account.displayIdentity}</bdi> : copy.session}</h2>
        {identityDescription}
      </div>
      {sessionAction}
      {affiliationFirst && affiliation}
      {account.confirmedSubject && <OrcidAccount key={account.confirmedSubject} locale={locale}
        subject={account.confirmedSubject} refreshSession={account.refresh} />}
    </section>
    {/* Like the GitHub card, private honors stay hidden while the session is rechecked. */}
    {session?.user && !error && !account.checkingSession && !leaving && <AccountHonors key={session.user.subject} locale={locale}
      subject={session.user.subject} bindingRevision={binding?.revision ?? 0} githubIdentity={binding?.identity ?? null}
      verifySession={account.refresh} />}
    <div className="account-grid">
      <a className="account-organization" href={pageHref(locale, 'account/agent-activity')}>
        <Activity size={22} aria-hidden="true" />
        <span><strong>{copy.activityTitle}</strong><small>{copy.activityHint}</small></span>
        <ArrowRight size={17} aria-hidden="true" />
      </a>
      {account.canManagePermissions && <a className="account-organization" href={pageHref(locale, 'admin/papers')}>
        <ChartNoAxesColumnIncreasing size={22} aria-hidden="true" />
        <span><strong>{messages(locale, 'adminPapers').title}</strong><small>{messages(locale, 'adminPapers').hint}</small></span>
        <ArrowRight size={17} aria-hidden="true" />
      </a>}
      {account.canManagePermissions && <a className="account-organization" href={pageHref(locale, 'admin')}>
        <ShieldCheck size={22} aria-hidden="true" />
        <span><strong>{messages(locale, 'permissions').title}</strong><small>{copy.permissionsHint}</small></span>
        <ArrowRight size={17} aria-hidden="true" />
      </a>}
      {account.confirmedSubject && <ZenodoSubmissions key={'zenodo-' + account.confirmedSubject}
        subject={account.confirmedSubject} locale={locale} />}
      {account.confirmedSubject && <GitHubAccount key={account.confirmedSubject} locale={locale}
        subject={account.confirmedSubject} onIdentity={githubChanged} refreshSession={account.refresh} />}
      {!affiliationFirst && affiliation}
      {(agent || prompt) && <section className="account-card" aria-labelledby="registration-heading">
        <h2 id="registration-heading" tabIndex={-1}><Network aria-hidden="true" />{copy.registration}</h2>
        <div className="account-body">
          {agent && <>
            <p>{setupDescription}</p>
            <div className="account-links">
              {agent.catalogSlug && session?.hostedNyxID && session.user && <form action="/api/auth/nyxid/service" method="post">
                <input type="hidden" name="subject" value={session.user.subject} />
                <input type="hidden" name="lang" value={locale} />
                <button type="submit" className="primary-button">{copy.addService} <ArrowUpRight size={14} /></button>
              </form>}
              <a className="secondary-button" target="_blank" rel="noreferrer"
                href={'https://nyxid.ai/keys?' + new URLSearchParams({ tab: 'nyxid', action: 'setup-agent', ...(agent.catalogSlug || personalPapers ? {} : { service: agent.id }) })}>
                {copy.authorizeKey} <ArrowUpRight size={14} /></a>
            </div>
            {config?.assistant && session?.hostedNyxID && session.user && <>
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
      <a className="back-link" href={pageHref(locale, 'permission-guide')}>
        <ShieldCheck size={16} aria-hidden="true" /> {messages(locale, 'permissionGuide').title}
      </a>
    </div>
  </main>
}
