import assert from 'node:assert/strict'
import test from 'node:test'
import { AssistantHost, z } from '@chronoai/nyx-assistant-sdk'
import { registerPortalTools, portalContext } from './portalTools.ts'
import type { Portal } from './portalTools.ts'
import { locales, portalPages } from './locale.ts'

const guest = { enabled: true, user: null }
const alice = { enabled: true, user: { subject: 'alice', name: 'Alice' } }
function setup() {
  const calls: string[] = []
  let subject: string | null = 'alice'
  const base = { name: 'Example', permissionNamespace: 'example', layout: 'workspace', theme: 'nyx' } as const
  const portal: Portal = {
    page: 'problems', locale: locales[0].code, base,
    navigate(page) { portal.page = page },
    language(locale) { portal.locale = locale },
    account: async () => alice,
    signIn() { calls.push('show sign-in'); return true },
    async logout(expected) { calls.push('logout ' + expected); return guest },
  }
  const host = new AssistantHost({ async turn() { throw Error('Unexpected service request') } }, () => portalContext(portal))
  const release = registerPortalTools(host, z, () => portal, () => subject)
  const capture = host.captureTools()
  const invoke = (name: string, args: unknown = {}) => capture.invoke(name, args, new AbortController().signal)
  return { portal, calls, invoke, release, capture, owner(value: string | null) { subject = value } }
}

test('Assistant navigation and language tools use the live portal routes', async () => {
  const { invoke, portal, capture, release } = setup()
  for (const page of portalPages) {
    assert.deepEqual(await invoke('navigate_page', { page }), { ok: true, value: { page } })
    assert.equal(portal.page, page)
  }
  const lastPage = portal.page
  for (const page of ['overview', 'studio', 'developers', 'identity', 'discussions', 'publishing']) {
    assert.equal((await invoke('navigate_page', { page })).ok, false)
  }
  assert.equal(portal.page, lastPage)
  for (const { code } of locales) {
    assert.equal((await invoke('set_language', { locale: code })).ok, true)
    assert.equal(portal.locale, code)
  }
  assert.equal((await invoke('set_language', { locale: 'unregistered' })).ok, false)
  assert.deepEqual(await invoke('portal_state'), { ok: true, value: capture.context() })
  assert.equal(JSON.stringify(capture.context()).includes('alice'), false)
  release()
  assert.equal((await invoke('navigate_page', { page: 'account' })).ok, false)
})

test('Assistant navigation opens the story and keeps it open when switching language', async () => {
  const { invoke, portal, release } = setup()
  assert.deepEqual(await invoke('navigate_page', { page: 'story' }), { ok: true, value: { page: 'story' } })
  assert.equal((await invoke('set_language', { locale: 'zh' })).ok, true)
  assert.equal(portal.page, 'story')
  assert.equal(portal.locale, 'zh')
  release()
})

test('Assistant sees the active contributor route while navigation uses the static page list', async () => {
  const { invoke, portal, capture, release } = setup()
  portal.page = 'contributor'
  assert.deepEqual(await invoke('portal_state'), { ok: true, value: portalContext(portal) })
  const schema = capture.tools.find(tool => tool.name === 'navigate_page')?.inputSchema
  assert.deepEqual(schema?.properties, { page: { type: 'string', enum: portalPages } })
  assert.equal((await invoke('navigate_page', { page: 'contributor' })).ok, false)
  assert.equal(portal.page, 'contributor')
  release()
})

test('account details and logout depend on the verified owner at the time of the call', async () => {
  const { invoke, calls, portal, owner } = setup()
  assert.deepEqual(await invoke('account_status'), { ok: true, value: { ...alice, signedIn: true } })
  portal.account = async () => { owner(null); return alice }
  assert.equal((await invoke('account_status')).ok, false)
  assert.deepEqual(await invoke('account_status'), { ok: true, value: { ...guest, signedIn: true } })
  assert.equal((await invoke('account_action', { action: 'sign_out' })).ok, false)
  assert.equal((await invoke('account_action', { action: 'sign_in' })).ok, true)
  owner('alice')
  assert.equal((await invoke('account_action', { action: 'sign_out' })).ok, true)
  assert.deepEqual(calls, ['show sign-in', 'logout alice'])
})
