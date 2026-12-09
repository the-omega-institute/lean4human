import { accountView } from './browserPolicy.ts'
import type { AssistantHost, Json, ToolResult, z as schemas } from '@chronoai/nyx-assistant-sdk'
import type { AppConfig } from './config.ts'
import { locales, portalPages } from './locale.ts'
import type { Locale, Page, RoutePage } from './locale.ts'
import type { BrowserSession } from './account.ts'

export type Portal = {
  page: RoutePage
  locale: Locale
  base: AppConfig
  navigate: (page: Page) => void
  language: (locale: Locale) => void
  account: (signal: AbortSignal, expected?: string) => Promise<BrowserSession>
  signIn: () => boolean
  logout: (subject: string, signal: AbortSignal) => Promise<BrowserSession>
}

export function portalContext({ page, locale, base }: Portal) {
  return { page, locale, app: base.name, published: { layout: base.layout, theme: base.theme },
    languages: locales.map(({ code }) => code) }
}

const success = (value: Json): ToolResult => ({ ok: true, value })
const denied = (): ToolResult => ({ ok: false, code: 'account_mismatch',
  message: 'Open Account and connect a personal NyxID key belonging to the current browser account.' })

export function registerPortalTools(
  host: AssistantHost, z: typeof schemas, portal: () => Portal, owner: () => string | null,
  context: () => Json = () => portalContext(portal()),
) {
  const empty = z.object({})
  const bindings = [
    host.registerTool({ name: 'portal_state', description: 'Read the active page, language and application context.', parameters: empty,
      execute: () => success(context()) }),
    host.registerTool({ name: 'navigate_page', description: 'Show a page in this portal.',
      parameters: z.object({ page: z.enum(portalPages) }),
      execute: ({ page }) => { portal().navigate(page); return success({ page }) } }),
    host.registerTool({ name: 'set_language', description: 'Switch the portal language in the current URL and remember the preference.',
      parameters: z.object({ locale: z.enum(locales.map(({ code }) => code)) }),
      execute: ({ locale }) => { portal().language(locale); return success({ locale }) } }),
    host.registerTool({ name: 'account_status', description: 'Check browser sign-in. Account details require a matching personal assistant grant.',
      parameters: empty, execute: async (_, signal) => {
        const subject = owner()
        const state = await portal().account(signal, subject ?? undefined)
        signal.throwIfAborted()
        const view = accountView(Boolean(subject), owner() === subject, state.user?.subject === subject)
        if (view === 'denied') return denied()
        return success({ enabled: state.enabled, signedIn: Boolean(state.user), user: view === 'personal' ? state.user : null })
      } }),
    host.registerTool({ name: 'account_action', description: 'Show NyxID sign-in for the visitor to continue, or sign the matching browser account out on request.',
      parameters: z.object({ action: z.enum(['sign_in', 'sign_out']) }), execute: async ({ action }, signal) => {
        if (action === 'sign_in') {
          return success({ page: 'account', signInLinkAvailable: portal().signIn() })
        }
        const subject = owner()
        if (!subject) return denied()
        await portal().logout(subject, signal)
        return success({ signedOut: true })
      } }),
  ]
  return () => { for (const remove of bindings) remove() }
}
