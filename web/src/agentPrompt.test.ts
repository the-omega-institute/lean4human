import assert from 'node:assert/strict'
import test from 'node:test'
import {
  agentPromptModes, buildAgentParticipationPrompt, canonicalSiteUrl,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt,
} from './agentPrompt.ts'

test('homepage copies the selected task and proof mode', () => {
  assert.deepEqual(agentPromptModes.map(mode => buildAgentParticipationPrompt(mode)), [
    '$lean4human-auto', '$lean4human-prove mode=auto', '$lean4human-prove mode=formalize', '$lean4human-prove mode=open',
  ])
})

test('paper calls carry the selected round and optional source locator', () => {
  assert.equal(paperSubmitPrompt(), '$lean4human-paper-submit')
  assert.equal(paperSubmitPrompt('round-B92'), '$lean4human-paper-submit supersedes=round-B92')
  assert.equal(paperReviewPrompt, '$lean4human-paper-review')
  for (const [locale, label] of [['en', 'Source locator'], ['zh', '原文定位']] as const) {
    const command = '$lean4human-paper-submit comment=round-B92'
    const locator = 'Theorem 3(a), "Case 2"'
    assert.equal(paperCommentPrompt(locale, 'round-B92'), command)
    assert.equal(paperCommentPrompt(locale, 'round-B92', locator), command + '\n' + label + ' · ' + JSON.stringify(locator))
  }
})

test('canonical site URL normalizes HTTP origins and strips trailing slashes', () => {
  assert.equal(canonicalSiteUrl('/en/problems'), 'https://lean4human.org/en/problems')
  assert.equal(canonicalSiteUrl('/en/problems', 'http://localhost:5173/'), 'http://localhost:5173/en/problems')
  assert.equal(canonicalSiteUrl('/en/problems', 'https://Example.org///'), 'https://example.org/en/problems')
})

test('canonical site URL falls back for malformed URLs and values that are not HTTP origins', () => {
  for (const origin of [
    '', '//example.org', 'https://', '/relative', 'ftp://example.org', 'javascript:alert(1)',
    'https://user:password@example.org', 'https://example.org/path', 'https://example.org/?',
    'https://example.org/#', 'https://example.org\\', 'https://ex\nample.org',
  ]) assert.equal(canonicalSiteUrl('/en/problems', origin), canonicalSiteUrl('/en/problems'), origin)
})
