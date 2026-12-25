import assert from 'node:assert/strict'
import test from 'node:test'
import en from './messages/en/home.json' with { type: 'json' }
import zh from './messages/zh/home.json' with { type: 'json' }
import {
  agentPromptModes, buildAgentParticipationPrompt, buildGoalPrompt, canonicalSiteUrl,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt, nominationPrompt,
} from './agentPrompt.ts'

const staging = 'https://just-for-staging.lean4human.org'

test('the same short command invokes the pinned skill in either language without overriding its defaults', () => {
  for (const site of ['https://lean4human.org', staging, 'https://lean4human-lean4human-staging.apps.nyxid.ai']) {
    for (const mode of agentPromptModes) {
      const task = buildAgentParticipationPrompt(mode, undefined, site)
      const { text, source } = buildGoalPrompt(task, zh)
      const pin = source.match(/\/blob\/([0-9a-f]{40})\/skills\//)?.[1]
      assert.ok(pin)
      const skill = mode === 'research' ? 'lean4human-auto' : 'lean4human-prove'
      assert.ok(source.endsWith('/' + skill + '/SKILL.md'))
      const args = mode === 'research' ? '' : ' mode=' + mode
      assert.equal(text, '/goal $' + skill + args + ' site=' + site + ' skills=' + pin)
      assert.equal(buildGoalPrompt(task, en).text, text)
    }
  }
})

test('an archive request preserves the exact site and edition and follows the same skill revision as Auto', () => {
  for (const copy of [en, zh]) {
    const problem = 'L4H-20261219-135309-6AD5-NaturalMultiplicationCommutes'
    const commit = '1'.repeat(40)
    const { text, source, cmaHref } = buildGoalPrompt({ skill: 'lean4human-paper-archive', site: staging, problem, commit }, copy)
    const pin = buildGoalPrompt(buildAgentParticipationPrompt('research'), copy).text.split(' skills=')[1]
    assert.equal(text, '/goal $lean4human-paper-archive site=' + staging + ' problem=' + problem + ' commit=' + commit + ' skills=' + pin)
    assert.ok(source.endsWith('/blob/' + pin + '/skills/lean4human-paper-archive/SKILL.md'))
    assert.equal(cmaHref, undefined)
  }
})

test('only explicit narrower account settings override the skill and only candidate byline fields cross the clipboard', () => {
  for (const goal of agentPromptModes) {
    for (const orcidSource of ['manual', 'linked', 'none'] as const) {
      const orcid = orcidSource === 'none' ? null : '0000-0002-1825-0097'
      const authorName = orcidSource === 'manual' ? '' : '王 "Ada" León'
      const preferences = { authorName, orcidSource, orcid, revision: 9746, subject: 'private-key' }
      for (const mode of ['lean', 'paper', 'doi'] as const) {
        const { text, cmaHref } = buildGoalPrompt(buildAgentParticipationPrompt(goal, { ...preferences, mode }, staging), zh)
        const [command, ...data] = text.split('\n')
        assert.doesNotMatch(text, /private-key|9746|authorship=|mode=preview|mode=submit/)
        assert.match(command, / site=https:\/\/just-for-staging\.lean4human\.org /)
        assert.equal(command.includes(' paper='), mode !== 'doi')
        if (mode !== 'doi') assert.ok(command.includes(' paper=' + mode + ' '))
        assert.deepEqual(data, mode === 'lean' ? [] : [JSON.stringify({ authorName, orcidSource, orcid })])
        if (cmaHref) assert.doesNotMatch(cmaHref, /León|1825-0097|authorName|private-key/)
      }
    }
  }
})

test('a missing binding never appears as verified or appends an empty byline', () => {
  const missing = { mode: 'doi', orcidSource: 'linked', orcid: null } as const
  const command = (authorName: string) => buildGoalPrompt(buildAgentParticipationPrompt('research', { ...missing, authorName }), en).text
  assert.doesNotMatch(command(''), /linked|\n/)
  assert.deepEqual(JSON.parse(command('J. Doe').split('\n')[1]), { authorName: 'J. Doe', orcidSource: 'none', orcid: null })
})

test('only the default autonomous research goal links to the public CMA entry', () => {
  const research = buildAgentParticipationPrompt('research')
  for (const copy of [en, zh]) {
    const { cmaHref } = buildGoalPrompt(research, copy)
    assert.ok(cmaHref)
    assert.match(cmaHref, /^https:\/\/cma\.nyxid\.ai\/api\/v1\/triggers\/public\/pub_[a-f0-9]{32}\/open\/plc_[a-f0-9]{32}$/)
    for (const mode of agentPromptModes.filter(mode => mode !== 'research')) {
      assert.equal(buildGoalPrompt(buildAgentParticipationPrompt(mode), copy).cmaHref, undefined)
    }
    assert.equal(buildGoalPrompt({ ...research, problem: 'specific' }, copy).cmaHref, undefined)
    assert.equal(buildGoalPrompt({ ...research, argument: 'custom' }, copy).cmaHref, undefined)
    assert.equal(buildGoalPrompt(paperReviewPrompt, copy).cmaHref, undefined)
    assert.equal(buildGoalPrompt({ skill: 'chrono-app-participate', goal: 'research' }, copy).cmaHref, undefined)
  }
})

test('claiming a nomination requires an explicit personal invocation for the selected item', () => {
  for (const copy of [en, zh]) {
    const { text, cmaHref } = buildGoalPrompt(nominationPrompt('abc123'), copy)
    assert.match(text, /lean4human-paper-submit nomination=abc123/)
    assert.match(text, /本人|my own/)
    assert.equal(cmaHref, undefined)
  }
})

test('paper goals cover complete works and objections while keeping the selected round and locator', () => {
  for (const [locale, copy, label] of [['en', en, 'Source locator'], ['zh', zh, '原文定位']] as const) {
    const render = (task: ReturnType<typeof paperSubmitPrompt>) => buildGoalPrompt(task, copy).text
    const submit = render(paperSubmitPrompt())
    assert.match(submit, /^\/goal .*lean4human-paper-submit.*(完整作品|complete work)/)
    assert.match(submit, locale === 'zh' ? /独立单题原作.*原生网页/ : /standalone question.*original webpage/i)
    assert.match(submit, locale === 'zh' ? /逐题.*同版原文.*章节.*可含多项/ : /each item.*same edition.*chapter.*may contain multiple items/i)
    assert.match(render(paperSubmitPrompt('round-B92')), /lean4human-paper-submit.*supersedes=round-B92/)
    const review = render(paperReviewPrompt)
    assert.match(review, /lean4human-paper-review.*(一轮|one round)/)
    assert.match(review, locale === 'zh' ? /新稿.*第三方题库.*Lean.*逐题拆投.*证据.*异议/
      : /new submissions.*object.*evidence.*third-party.*Lean.*one submission per question/i)
    assert.match(review, locale === 'zh' ? /独立单题原作/ : /standalone question/i)
    const locator = 'Theorem 3(a), "Case 2"\n$&'
    const comment = render(paperCommentPrompt(locale, 'round-B92'))
    assert.match(comment, /lean4human-paper-submit.*comment=round-B92/)
    assert.ok(!comment.includes(label))
    assert.ok(render(paperCommentPrompt(locale, 'round-B92', locator)).includes(label + ' · ' + JSON.stringify(locator)))
  }
})

test('account setup uses only the host skill and preserves the selected service', () => {
  for (const copy of [en, zh]) {
    const goal = 'Connect https://service.example using service abc-123'
    const { text, source } = buildGoalPrompt({ skill: 'chrono-app-participate', goal }, copy)
    assert.match(text, /^\/goal .*chrono-app-participate/)
    assert.ok(text.includes(goal) && text.includes(source))
    assert.match(source, /\/lean4human\/blob\/dev\/.agents\/skills\/chrono-app-participate\/SKILL.md$/)
    assert.doesNotMatch(text, /lean4human-agent-skills|stable release|稳定版/)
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
