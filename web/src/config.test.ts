import assert from 'node:assert/strict'
import { test } from 'node:test'
import { isAppConfig } from './config.ts'
import type { AppConfig } from './config.ts'

const base: AppConfig = { name: 'Fixture', permissionNamespace: 'fixture', layout: 'workspace', theme: 'nyx' }

test('all supported deployed layout and palette pairs validate', () => {
  for (const layout of ['workspace', 'gallery', 'focus', 'corporate'] as const) {
    for (const theme of ['nyx', 'cma', 'chronoai'] as const) {
      const chosen = { ...base, layout, theme }
      assert.ok(isAppConfig(chosen))
    }
  }
})

test('config validation respects Unicode names and known options', () => {
  assert.ok(isAppConfig({ ...base, name: '🌙'.repeat(80) }))
  for (const name of ['', '  ', ' tab ', 'tab\tstop', '🌙'.repeat(81)]) {
    assert.equal(isAppConfig({ ...base, name }), false)
  }
  assert.equal(isAppConfig({ ...base, layout: 'toString' }), false)
  assert.equal(isAppConfig({ ...base, theme: 'light' }), false)
})

test('the Assistant flag accepts booleans', () => {
  const enabled = { ...base, assistant: true }
  assert.ok(isAppConfig(enabled))
  assert.equal(isAppConfig({ ...base, assistant: 'true' }), false)
})

test('deployment service access rejects invalid catalog links', () => {
  const published = { ...base, agentService: { id: 'registered-id', catalogSlug: 'lean4human' } }
  assert.ok(isAppConfig(published))
  assert.ok(isAppConfig({ ...base, agentService: { id: 'custom-connection' } }))
  for (const agentService of [null, {}, { id: '' }, { id: 'ok', catalogSlug: '../keys' }]) {
    assert.equal(isAppConfig({ ...base, agentService }), false)
  }
})
