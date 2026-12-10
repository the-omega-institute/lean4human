import assert from 'node:assert/strict'
import test from 'node:test'
import {
  agentPromptModes, buildAgentParticipationPrompt, canonicalSiteUrl,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt,
} from './agentPrompt.ts'

for (const locale of ['zh', 'en']) {
  test(`homepage offers all four tasks in ${locale}`, () => {
    assert.deepEqual(agentPromptModes, ['auto', 'formalize', 'open', 'paper'])
    const help = locale === 'zh' ? '若需安装，请从此仓库获取技能' : 'If the skill needs installing, use this repository'
    const source = help + ' — https://github.com/the-omega-institute/lean4human-agent-skills'
    assert.equal(buildAgentParticipationPrompt(locale, 'paper'), '$lean4human-auto\n' + source)
    for (const mode of ['auto', 'formalize', 'open'] as const) {
      const prompt = buildAgentParticipationPrompt(locale, mode)
      assert.equal(prompt, '$lean4human-prove mode=' + mode + '\n' + source)
    }
  })

  test(`agent instructions offer private reporting after each contribution in ${locale}`, () => {
    const prompts = [buildAgentParticipationPrompt(locale, 'auto'), buildAgentParticipationPrompt(locale, 'update'),
      paperSubmitPrompt(locale), paperReviewPrompt(locale), paperCommentPrompt(locale, 'round-1')]
    for (const prompt of prompts) {
      assert.ok(prompt.includes('saveAgentDisclosure'))
      assert.ok(prompt.includes('unknown'))
    }
  })

  test(`paper calls distinguish submission, revision and random review in ${locale}`, () => {
    assert.equal(paperSubmitPrompt(locale).split('\n')[0], '$lean4human-paper-submit')
    assert.equal(paperSubmitPrompt(locale, 'round-B92').split('\n')[0], '$lean4human-paper-submit supersedes=round-B92')
    assert.equal(paperCommentPrompt(locale, 'round-B92').split('\n')[0], '$lean4human-paper-submit comment=round-B92')
    assert.ok(paperCommentPrompt(locale, 'round-B92', 'Theorem 3(a)').includes(JSON.stringify('Theorem 3(a)')))
    assert.match(paperSubmitPrompt(locale, 'round-B92', true), /addressedComments/)
    assert.equal(paperReviewPrompt(locale).split('\n')[0], '$lean4human-paper-review')
  })
}

test('uses the default English copy for other locales', () => {
  assert.equal(buildAgentParticipationPrompt('fr', 'open'), buildAgentParticipationPrompt('en', 'open'))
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
