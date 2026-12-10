import assert from 'node:assert/strict'
import test from 'node:test'
import {
  agentPromptModes, buildAgentParticipationPrompt, canonicalSiteUrl,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt,
} from './agentPrompt.ts'

for (const locale of ['zh', 'en']) {
  test(`homepage defaults to autonomous research and offers three single-topic modes in ${locale}`, () => {
    assert.deepEqual(agentPromptModes, ['research', 'auto', 'formalize', 'open'])
    const help = locale === 'zh' ? '若需安装，请从此仓库获取技能' : 'If the skill needs installing, use this repository'
    const researchHelp = locale === 'zh'
      ? '持续领取社区科研任务，完成一项就接下一项。如果尚未安装技能，或当前版本做完一篇就停止，请从这里安装或更新'
      : 'Keep taking community research tasks after each contribution. If the skill is missing or stops after one paper, install or update it from'
    for (const mode of agentPromptModes) {
      const command = mode === 'research' ? '$lean4human-auto' : '$lean4human-prove mode=' + mode
      const lines = buildAgentParticipationPrompt(locale, mode).split('\n')
      const source = (mode === 'research' ? researchHelp : help) + ' — https://github.com/the-omega-institute/lean4human-agent-skills'
      assert.deepEqual(lines.slice(0, 2), [command, source])
      assert.equal(lines.length, 3)
      assert.ok(lines[2].includes('agentDisclosure.agents'))
      assert.ok(lines[2].includes(locale === 'zh' ? '停止参与和提交' : 'stop participating and submitting'))
    }
  })

  test(`agent instructions attach each role to the original submission in ${locale}`, () => {
    const prompts = [buildAgentParticipationPrompt(locale, 'auto'), buildAgentParticipationPrompt(locale, 'update'),
      paperSubmitPrompt(locale), paperReviewPrompt(locale), paperCommentPrompt(locale, 'round-1')]
    for (const prompt of prompts) {
      for (const field of ['agentDisclosure.agents', 'tool', 'model', 'role', 'chrono-harness']) assert.ok(prompt.includes(field))
      assert.ok(prompt.includes(locale === 'zh' ? '任何一人无法确认' : 'If any model cannot be confirmed'))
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
