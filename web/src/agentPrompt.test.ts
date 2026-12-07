import assert from 'node:assert/strict'
import test from 'node:test'
import {
  agentPromptModes, buildAgentParticipationPrompt, defaultPortalOrigin, normalizePortalOrigin,
} from './agentPrompt.ts'

test('normalizes HTTP and HTTPS URLs to their origins', () => {
  assert.equal(normalizePortalOrigin('https://example.org/'), 'https://example.org')
  assert.equal(normalizePortalOrigin('  https://EXAMPLE.org:443/catalog?q=proof#top \n'), 'https://example.org')
  assert.equal(normalizePortalOrigin('http://localhost:5173/en/problems/'), 'http://localhost:5173')
})

test('falls back for missing, invalid or non-HTTP origins', () => {
  assert.equal(defaultPortalOrigin, 'https://lean4human-lean4human.apps.nyxid.ai')
  for (const input of [undefined, null, '', ' \n ', 'null', 'not a URL', '//example.org', 'https://', 'file://', 'file:///tmp/a', 'ftp://example.org', 'blob:https://example.org/id']) {
    assert.equal(normalizePortalOrigin(input), defaultPortalOrigin, String(input))
  }
})

test('rejects URLs with a username, a password or both', () => {
  for (const input of ['https://user@example.org', 'https://:secret@example.org', 'http://user:secret@example.org']) {
    assert.equal(normalizePortalOrigin(input), defaultPortalOrigin)
  }
})

test('exports the three participation modes in display order', () => {
  assert.deepEqual(agentPromptModes, ['auto', 'formalize', 'open'])
})

for (const locale of ['en', 'zh']) {
  const all = `/api/v1/problems?tag.status=unproved&locale=${locale}`
  const formalize = `/api/v1/problems?tag.status=unproved&tag.form=proved-in-source&locale=${locale}`
  const open = `/api/v1/problems?tag.status=unproved&tag.form=open-question&tag.form=conjecture&locale=${locale}`
  const hot = `/api/v1/problems/hot?locale=${locale}`
  const modePaths = {
    auto: [formalize, open, hot, all],
    formalize: [formalize, all],
    open: [open, hot],
  }

  for (const mode of agentPromptModes) {
    test(`builds the ${locale} ${mode} prompt with the topic workflow and exact URLs`, () => {
      const origin = 'http://localhost:5173'
      const prompt = buildAgentParticipationPrompt(locale, mode, ` ${origin}/preview?test=1#copy `)
      const urls = Array.from(prompt.matchAll(/`(https?:\/\/[^`]+)`/g), match => match[1])
      const paths = [`/${locale}/problems`, ...modePaths[mode], `/api/v1/problems/{problemId}?locale=${locale}`]
      assert.deepEqual(urls, paths.map(path => origin + path))

      for (const fragment of [
        'gh auth status', 'git --version', 'curl --version', 'elan', 'lake',
        'statement', 'assumptions', 'leanStatement', 'references', 'title', 'repository.url',
        'target.baselineSha', 'target.sourcePath', 'target.proofPath', 'status', 'acceptedSolution', 'problemId',
        'status == "unproved"', 'acceptedSolution == null', 'gh pr list -R <owner>/<repo>',
        'gh repo fork <repository.url> --clone', 'git fetch upstream',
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

test('uses the public portal when the origin is omitted or invalid', () => {
  const prompt = buildAgentParticipationPrompt('en', 'auto')
  assert.ok(prompt.includes(defaultPortalOrigin + '/en/problems'))
  assert.equal(buildAgentParticipationPrompt('en', 'auto', 'null'), prompt)
})

test('uses English text and English portal routes for other locales', () => {
  assert.equal(buildAgentParticipationPrompt('fr', 'open'), buildAgentParticipationPrompt('en', 'open'))
})
