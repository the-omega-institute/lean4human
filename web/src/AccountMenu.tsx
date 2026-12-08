import { useLayoutEffect, useRef, useState } from 'react'
import { Activity, BookOpen, CircleUserRound, Fingerprint, LogIn, LogOut, Network, RefreshCw, ShieldCheck } from 'lucide-react'
import { signInHref } from './account'
import type { BrowserSession } from './account'
import { HeaderMenu } from './HeaderMenu'
import { pageHref } from './locale'
import type { Locale } from './locale'
import { messages, oauthSetupHref } from './messages'
import type { BrowserAccount } from './useBrowserAccount'

export function AccountMenu({ account, label, locale, page, atService, showService = true, onOpenChange }: {
  account: BrowserAccount; label: string; locale: Locale
  page: string; atService: boolean; showService?: boolean
  onOpenChange: (open: boolean) => void
}) {
  const atActivity = page === 'account/agent-activity'
  const copy = messages(locale, 'account')
  const href = pageHref(locale, 'account')
  const { session, leaving, error } = account
  const user = session?.user
  const identity = account.displayIdentity
  const [signedOut, setSignedOut] = useState<BrowserSession | null>(null)
  const sessionGroup = useRef<HTMLDivElement>(null)

  // Keep focus inside the disclosure when the initiating button disappears.
  useLayoutEffect(() => {
    const group = sessionGroup.current
    if (group && document.activeElement === group) {
      group.querySelector<HTMLElement>('button:enabled, a[href]')?.focus()
    }
  }, [session, leaving, error])

  function retry() {
    sessionGroup.current?.focus({ preventScroll: true })
    void account.refresh()
  }

  async function logout(subject: string) {
    sessionGroup.current?.focus({ preventScroll: true })
    try { setSignedOut(await account.logout(subject)) } catch { /* The shared session supplies the error and retry action. */ }
  }

  let status
  let action
  if (error) {
    status = copy[error]
    action = <button type="button" onClick={retry}><RefreshCw size={18} aria-hidden="true" />{copy.check}</button>
  } else if (!session) {
    status = copy.checking
  } else if (user) {
    status = <>{copy.signedInAs} <strong><bdi translate="no">{identity}</bdi></strong></>
    action = <button type="button" className="account-logout" aria-live="polite" disabled={leaving} onClick={() => void logout(user.subject)}>
      <LogOut size={18} aria-hidden="true" />{leaving ? copy.signingOut : copy.signOut}
    </button>
  } else if (session.enabled) {
    if (signedOut === session) status = copy.signedOut
    action = <a className="account-sign-in" href={signInHref(locale, atActivity ? 'agent-activity' : undefined)}><LogIn size={18} aria-hidden="true" />{copy.signIn}</a>
  } else {
    status = signedOut === session ? copy.signedOut + ' ' + copy.signInDisabled : copy.signInDisabled
    action = <a href={oauthSetupHref(locale)} target="_blank" rel="noreferrer"><BookOpen size={18} aria-hidden="true" />{copy.setup}</a>
  }

  return <HeaderMenu className="account-menu" label={identity ? [label, identity].join(', ') : label} onOpenChange={onOpenChange} summary={<>
    <CircleUserRound className="account-symbol" size={19} aria-hidden="true" />
    <span className="account-trigger-label">{identity ? <bdi translate="no">{identity}</bdi> : label}</span>
  </>}>
    <p className="account-menu-status" role="status">{status}</p>
    <a href={href} aria-current={page === 'account' && !atService ? 'page' : undefined}>
      <Fingerprint size={20} aria-hidden="true" />
      <span><strong>{copy.title}</strong><small>{copy.centerHint}</small></span>
    </a>
    {user && <a href={pageHref(locale, 'account/agent-activity')} aria-current={atActivity ? 'page' : undefined}>
      <Activity size={20} aria-hidden="true" /><span>{copy.activityTitle}</span>
    </a>}
    {showService && <a href={href + '#registration-heading'} aria-current={atService ? 'location' : undefined}>
      <Network size={20} aria-hidden="true" />
      <span><strong>{copy.registration}</strong><small>{copy.serviceHint}</small></span>
    </a>}
    {account.canManagePermissions && <a href={pageHref(locale, 'admin')} aria-current={page === 'admin' ? 'page' : undefined}>
      <ShieldCheck size={20} aria-hidden="true" />
      <span><strong>{messages(locale, 'permissions').title}</strong><small>{copy.permissionsHint}</small></span>
    </a>}
    <div ref={sessionGroup} className="account-menu-session" role="group" aria-label={copy.session} tabIndex={-1}>
      {action}
    </div>
  </HeaderMenu>
}
