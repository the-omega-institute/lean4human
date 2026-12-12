import { lazy, Suspense, useEffect, useRef, useState } from 'react'
import { AccountMenu } from './AccountMenu'
import { Account } from './AccountPage'
import { PermissionGuide } from './PermissionGuide'
import { PermissionsPage } from './PermissionsPage'
import type { AppConfig } from './config'
import type { Locale } from './locale'
import { messages } from './messages'
import { useBrowserAccount } from './useBrowserAccount'

const AdminPapersPage = lazy(() => import('./AdminPapersPage'))

export function useAccountShell(page: string, locale: Locale, config: AppConfig | null, showService = true) {
  const [menuOpen, setMenuOpen] = useState(false)
  const account = useBrowserAccount(menuOpen || page === 'account' || page === 'admin')
  const [serviceChatOwner, setServiceChatOwner] = useState<string | null>(null)
  const subject = account.session?.user?.subject ?? null
  const serviceChat = Boolean(account.session?.hostedNyxID && subject && subject === serviceChatOwner && config?.agentService)
  useEffect(() => { setServiceChatOwner(null) }, [subject])

  const atService = page === 'account' && location.hash === '#registration-heading'
  const destination = atService ? 'registration-heading' : page
  const previousDestination = useRef(destination)
  useEffect(() => {
    if (atService && showService) {
      const heading = document.getElementById('registration-heading')
      heading?.focus({ preventScroll: true })
      heading?.scrollIntoView({ block: 'start' })
    } else if (previousDestination.current !== destination) {
      const heading = page === 'account' && !location.hash ? 'account-heading'
        : page === 'admin/papers' ? 'admin-papers-heading' : page === 'admin' ? 'permissions-heading' : page === 'permission-guide' ? 'permission-guide' : null
      if (heading) document.getElementById(heading)?.focus({ preventScroll: true })
    }
    previousDestination.current = destination
  }, [page, destination, atService, showService, locale])

  const menu = <AccountMenu account={account} label={messages(locale, 'shell').account} locale={locale}
    page={page} atService={atService}
    showService={showService} onOpenChange={setMenuOpen} />

  let content = null
  let title: string | undefined
  switch (page) {
    case 'account':
      content = <Account config={config} locale={locale} account={account} serviceChat={serviceChat}
        changeChat={() => setServiceChatOwner(serviceChat ? null : subject)} />
      title = messages(locale, 'account').title
      break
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
  return { account, subject, serviceChat, menu, content, title }
}
