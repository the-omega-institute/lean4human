import assert from 'node:assert/strict'
import test from 'node:test'
import {
  agentPromptModes, buildAgentParticipationPrompt, buildSkillDispatchPrompt, canonicalSiteOrigin,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt, skillEntryPath, skillEntryUrl,
} from './agentPrompt.ts'

for (const locale of ['zh', 'en']) {
  test(`proof calls select each requested mode in ${locale}`, () => {
    assert.deepEqual(agentPromptModes, ['auto', 'formalize', 'open'])
    for (const mode of agentPromptModes) {
      const prompt = buildAgentParticipationPrompt(locale, mode)
      assert.equal(prompt.split('\n')[0], '$lean4human-prove mode=' + mode)
      assert.ok(prompt.includes('https://github.com/the-omega-institute/lean4human-agent-skills'))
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

test('skill entry normalizes HTTP origins and strips trailing slashes', () => {
  assert.equal(canonicalSiteOrigin, 'https://lean4human.org')
  assert.equal(skillEntryPath, '/skill.md')
  assert.equal(skillEntryUrl(), 'https://lean4human.org/skill.md')
  assert.equal(skillEntryUrl('http://localhost:5173/'), 'http://localhost:5173/skill.md')
  assert.equal(skillEntryUrl('https://Example.org///'), 'https://example.org/skill.md')
})

test('skill entry falls back for malformed URLs and values that are not HTTP origins', () => {
  for (const origin of [
    '', '//example.org', 'https://', '/relative', 'ftp://example.org', 'javascript:alert(1)',
    'https://user:password@example.org', 'https://example.org/path', 'https://example.org/?',
    'https://example.org/#', 'https://example.org\\', 'https://ex\nample.org',
  ]) assert.equal(skillEntryUrl(origin), skillEntryUrl(), origin)
})

test('dispatch prompt is one line in Chinese and English', () => {
  assert.equal(buildSkillDispatchPrompt('en'), 'Read https://lean4human.org/skill.md and follow the instructions.')
  assert.equal(buildSkillDispatchPrompt('zh', 'https://preview.example/'),
    '请阅读 https://preview.example/skill.md 并按说明参与 Lean4Human 形式化证明。')
  assert.equal(buildSkillDispatchPrompt('fr', 'invalid'), buildSkillDispatchPrompt('en'))
})
