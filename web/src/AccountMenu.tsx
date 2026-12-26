import { useState } from 'react'
import { ChartNoAxesColumnIncreasing, Activity, BookOpen, CircleUserRound, Fingerprint, LogIn, LogOut, Network, RefreshCw, ShieldCheck } from 'lucide-react'
import { signInHref } from './account'
import type { BrowserSession } from './account'
import { MenuItem } from '@headlessui/react'
import { HeaderMenu } from './HeaderMenu'
import { pageHref } from './locale'
import { paperHref } from './paperRoutes'
import type { Locale } from './locale'
import { messages, oauthSetupHref } from './messages'
import type { BrowserAccount } from './useBrowserAccount'

export function AccountMenu({ account, label, locale, page, showService = true, onOpenChange }: {
  account: BrowserAccount; label: string; locale: Locale
  page: string; showService?: boolean
  onOpenChange: (open: boolean) => void
}) {
  const atActivity = page === 'account/agent-activity'
  const copy = messages(locale, 'account')
  const href = pageHref(locale, 'account')
  const { session, leaving, error } = account
  const user = session?.user
  const identity = account.displayIdentity
  const [signedOut, setSignedOut] = useState<BrowserSession | null>(null)
  async function logout(subject: string) {
    try { setSignedOut(await account.logout(subject)) } catch { /* The shared session supplies the error and retry action. */ }
  }

  let status
  let action
  if (error) {
    status = copy[error]
    action = <button type="button" onClick={() => void account.refresh()}><RefreshCw size={18} aria-hidden="true" />{copy.check}</button>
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

  return <HeaderMenu onOpenChange={onOpenChange} className="account-menu" label={identity ? [label, identity].join(', ') : label} summary={<>
    <CircleUserRound className="account-symbol" size={19} aria-hidden="true" />
    <span className="account-trigger-label">{identity ? <bdi translate="no">{identity}</bdi> : label}</span>
  </>}>
    <p className="account-menu-status" role="status">{status}</p>
    <MenuItem as="a" href={href} aria-current={page === 'account' ? 'page' : undefined}>
      <Fingerprint size={20} aria-hidden="true" />
      <span><strong>{copy.title}</strong><small>{copy.centerHint}</small></span>
    </MenuItem>
    {user && <MenuItem as="a" href={paperHref(locale, { mine: true })}>
      <BookOpen size={20} aria-hidden="true" /><span>{copy.paperMine}</span>
    </MenuItem>}
    {user && <MenuItem as="a" href={pageHref(locale, 'account/agent-activity')} aria-current={atActivity ? 'page' : undefined}>
      <Activity size={20} aria-hidden="true" /><span>{copy.activityTitle}</span>
    </MenuItem>}
    {user && <MenuItem as="a" href={pageHref(locale, 'account/settings')} aria-current={page === 'account/settings' ? 'page' : undefined}>
      <CircleUserRound size={20} aria-hidden="true" /><span>{copy.navSettings}</span>
    </MenuItem>}
    {showService && <MenuItem as="a" href={pageHref(locale, 'account/agent')} aria-current={page === 'account/agent' ? 'page' : undefined}>
      <Network size={20} aria-hidden="true" />
      <span><strong>{copy.registration}</strong><small>{copy.serviceHint}</small></span>
    </MenuItem>}
    {account.canManagePermissions && <div role="group" aria-label={copy.management} className="account-menu-management">
      <MenuItem as="a" href={pageHref(locale, 'admin/papers')} aria-current={page === 'admin/papers' ? 'page' : undefined}>
        <ChartNoAxesColumnIncreasing size={20} aria-hidden="true" /><span>{messages(locale, 'adminPapers').title}</span>
      </MenuItem>
      <MenuItem as="a" href={pageHref(locale, 'admin')} aria-current={page === 'admin' ? 'page' : undefined}>
        <ShieldCheck size={20} aria-hidden="true" />
        <span><strong>{messages(locale, 'permissions').title}</strong><small>{copy.permissionsHint}</small></span>
      </MenuItem>
    </div>}
    <div className="account-menu-session" role="group" aria-label={copy.session}>
      {action && <MenuItem disabled={leaving}>{action}</MenuItem>}
    </div>
  </HeaderMenu>
}
