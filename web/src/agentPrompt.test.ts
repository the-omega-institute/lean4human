import assert from 'node:assert/strict'
import test from 'node:test'
import { agentPromptModes, buildAgentParticipationPrompt, paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt } from './agentPrompt.ts'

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
