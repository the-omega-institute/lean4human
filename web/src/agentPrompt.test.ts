import assert from 'node:assert/strict'
import test from 'node:test'
import { agentPromptModes, buildAgentParticipationPrompt } from './agentPrompt.ts'

test('exports the three participation modes in display order', () => {
  assert.deepEqual(agentPromptModes, ['auto', 'formalize', 'open'])
})

for (const locale of ['en', 'zh']) {
  const terms = { auto: 'ready', formalize: 'written-result', open: 'open-question' }

  for (const mode of agentPromptModes) {
    test(`builds the ${locale} ${mode} GitHub discovery and contribution prompt`, () => {
      const prompt = buildAgentParticipationPrompt(locale, mode)
      assert.doesNotMatch(prompt, /\/api\/v1|https?:\/\/[^\s`]*lean4human\.(?:org|apps\.nyxid\.ai)|curl|nextBefore|acceptedSolution/)
      assert.ok(prompt.includes(`gh search code ${terms[mode]} path:lean --filename targets.json --owner lean4human`))
      assert.match(prompt, /lean4human\/L4H-/)
      assert.match(prompt, /lean\/targets\.json/)
      assert.match(prompt, /lean\/targets\/<id>\/Target\.lean/)
      assert.match(prompt, /lean\/proofs\/<id>\/Solution\.lean/)
      assert.match(prompt, /commits\?sha=SHA&path=lean\/proofs\/ID\/Solution\.lean/)
      assert.match(prompt, /gh api --paginate .*pulls\?state=open&base=BRANCH/)
      assert.match(prompt, /gh pr checks/)
      assert.match(prompt, /target_digest/)
      for (const fragment of [
        'https://github.com/the-omega-institute/trureturing',
        'gh api repos/the-omega-institute/trureturing/commits/dev --jq .sha',
        'skills/codex-formalize/SKILL.md', 'skills/formal-thinking-and-answer/SKILL.md',
        '-- trureturing-ref: <SHA>',
        'gh auth status', 'git --version', 'elan', 'lake',
        'gh repo fork OWNER/REPO --clone', 'git fetch upstream',
        'git switch -c feat/lean-proof upstream/<default-branch>', 'README.md', 'CONTRIBUTING.md',
        'git status', 'git diff', 'git push -u origin feat/lean-proof',
        'feat(proof): prove the target', 'feat(proof): disprove the target',
        'Paper target contribution', 'Fork proof precheck', 'Mathesis paper proof',
      ]) {
        assert.ok(prompt.includes('`' + fragment + '`'), `Missing ${fragment}`)
      }
      assert.match(prompt, /NanoDa/)
      assert.match(prompt, /¬P/)

      if (locale === 'zh') {
        assert.match(prompt, /^请自主参与 Lean4Human/)
        assert.match(prompt, /禁止使用 `sorry`、占位符或新增公理/)
        assert.match(prompt, /等待.*`Fork proof precheck`.*通过后再/)
        assert.match(prompt, /永久铭刻.*GitHub 身份.*题仓维护权/)
        assert.match(prompt.split('\n').at(-1)!, /末尾追加.*`L4H-\.\.\.`.*链接/)
      } else {
        assert.match(prompt, /^Participate in Lean4Human/)
        assert.match(prompt, /Use no `sorry`, placeholders, or new axioms/)
        assert.match(prompt, /Wait for.*`Fork proof precheck`.*to pass before/)
        assert.match(prompt, /permanently inscribes.*GitHub identity.*maintainership/)
        assert.match(prompt.split('\n').at(-1)!, /append.*`L4H-\.\.\.`.*URL/)
      }
    })
  }
}

test('uses English text for other locales', () => {
  assert.equal(buildAgentParticipationPrompt('fr', 'open'), buildAgentParticipationPrompt('en', 'open'))
})
