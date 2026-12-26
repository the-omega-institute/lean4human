import { lazy, Suspense, useEffect, useRef, useState } from 'react'
import { AccountMenu } from './AccountMenu'
import { Account } from './AccountPage'
import { PermissionGuide } from './PermissionGuide'
import { PermissionsPage } from './PermissionsPage'
import type { AppConfig } from './config'
import { accountPages, pageHref, type AccountPage, type Locale } from './locale'
import { messages } from './messages'
import { useBrowserAccount } from './useBrowserAccount'

const AdminPapersPage = lazy(() => import('./AdminPapersPage'))

const pageLabels = {
  account: 'navOverview',
  'account/contributions': 'navContributions',
  'account/agent-activity': 'activityTitle',
  'account/settings': 'navSettings',
  'account/agent': 'navAgent',
} satisfies Record<AccountPage, string>

export function AccountNavigation({ page, locale, showService }: { page: AccountPage; locale: Locale; showService: boolean }) {
  const copy = messages(locale, 'account')
  return <nav className="account-nav" aria-label={copy.title}>
    {accountPages.map(path => path === 'account/agent' && !showService && page !== path ? null :
      <a key={path} href={pageHref(locale, path)} aria-current={page === path ? 'page' : undefined}>{copy[pageLabels[path]]}</a>)}
  </nav>
}

export function useAccountShell(page: string, locale: Locale, config: AppConfig | null, showService = true) {
  const [menuOpen, setMenuOpen] = useState(false)
  const account = useBrowserAccount(menuOpen || page === 'account' || page === 'admin')
  const [serviceChatOwner, setServiceChatOwner] = useState<string | null>(null)
  const subject = account.session?.user?.subject ?? null
  const serviceChat = Boolean(account.session?.hostedNyxID && subject && subject === serviceChatOwner && config?.agentService)
  useEffect(() => { setServiceChatOwner(null) }, [subject])

  const previousDestination = useRef(page)
  useEffect(() => {
    if (previousDestination.current !== page) {
      const heading = page === 'admin/papers' ? 'admin-papers-heading' : page === 'admin' ? 'permissions-heading' : page === 'permission-guide' ? 'permission-guide' : null
      if (heading) document.getElementById(heading)?.focus({ preventScroll: true })
    }
    previousDestination.current = page
  }, [page])

  const menu = <AccountMenu account={account} label={messages(locale, 'shell').account} locale={locale}
    page={page}
    showService={showService} onOpenChange={setMenuOpen} />

  let content = null
  let title: string | undefined
  const current = accountPages.find(path => page === path)
  const navigation = current && <AccountNavigation page={current} locale={locale} showService={showService} />
  if (current) {
    const copy = messages(locale, 'account')
    title = current === 'account' ? copy.title : copy[pageLabels[current]]
    if (current !== 'account/agent-activity') {
      content = <Account key={current} page={current} title={title} navigation={navigation}
        config={config} locale={locale} account={account} serviceChat={serviceChat}
        changeChat={() => setServiceChatOwner(serviceChat ? null : subject)} />
    }
  } else switch (page) {
    case 'admin':
      content = <PermissionsPage locale={locale} account={account} />
      title = messages(locale, 'permissions').title
      break
    case 'admin/papers':
      title = messages(locale, 'adminPapers').title
      content = <Suspense fallback={<main className="shell" aria-busy="true"><h1>{title}</h1></main>}>
        <AdminPapersPage locale={locale} account={account} /></Suspense>
      break
    case 'permission-guide':
      content = <PermissionGuide locale={locale} />
      title = messages(locale, 'permissionGuide').title
      break
  }
  return { account, subject, serviceChat, menu, content, title, navigation }
}
