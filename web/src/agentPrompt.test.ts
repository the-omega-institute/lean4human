import assert from 'node:assert/strict'
import test from 'node:test'
import en from './messages/en/home.json' with { type: 'json' }
import zh from './messages/zh/home.json' with { type: 'json' }
import {
  agentPromptModes, buildAgentParticipationPrompt, buildGoalPrompt, canonicalSiteUrl,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt, nominationPrompt,
} from './agentPrompt.ts'

test('the archive action only previews the selected release on the originating site', () => {
  for (const copy of [en, zh]) {
    const site = 'https://lean4human-lean4human-staging.apps.nyxid.ai'
    const problem = 'L4H-20261219-135309-6AD5-NaturalMultiplicationCommutes'
    const commit = '1'.repeat(40)
    const { text, source, cmaHref } = buildGoalPrompt({ skill: 'lean4human-paper-archive', site, problem, commit }, copy)
    assert.equal(text.split('\n')[0], '/goal $lean4human-paper-archive site=' + site + ' problem=' + problem + ' commit=' + commit + ' mode=preview')
    assert.ok(text.includes(copy.agentArchivePreview))
    assert.match(source, /^https:\/\/github\.com\/the-omega-institute\/lean4human-agent-skills\/blob\/[0-9a-f]{40}\/skills\/lean4human-paper-archive\/SKILL\.md$/)
    assert.ok(text.endsWith(source))
    assert.doesNotMatch(text, /mode=submit|mode=readback/)
    assert.equal(cmaHref, undefined)
  }
})

test('each home goal names the skill, scopes the work and checks stable releases', () => {
  for (const copy of [en, zh]) {
    for (const mode of agentPromptModes) {
      const { text, source } = buildGoalPrompt(buildAgentParticipationPrompt(mode), copy)
      assert.equal(source, 'https://github.com/the-omega-institute/lean4human-agent-skills')
      assert.ok(text.includes(source))
      assert.match(text, copy === zh ? /^\/goal 使用 / : /^\/goal Use /)
      assert.doesNotMatch(text, /(?:^|\s)[$/]lean4human-|\{\w+\}/)
      assert.match(text, copy === zh ? /未安装.*安装.*启动.*执行.*稳定版.*继续/ : /install.*startup.*work.*stable.*keep/is)
      const goal = text.split('\n')[0]
      if (mode === 'research') {
        assert.match(goal, /lean4human-auto.*(下一项|next task)/)
        assert.match(goal, /站内开放问题|open problems on Lean4Human/i)
        assert.match(goal, /检索.*新旧论文.*猜想.*开放问题|search.*old and new papers.*conjectures.*open questions/i)
        assert.match(goal, /反例.*停止|counterexamples.*stop/i)
      } else {
        assert.ok(goal.includes('lean4human-prove') && goal.includes('mode=' + mode))
        assert.match(goal, /验证.*PR|verify.*PR/i)
        assert.doesNotMatch(goal, /下一项|next task/)
      }
    }
  }
})

test('home always copies the original three lines without topic settings', () => {
  for (const copy of [en, zh]) {
    for (const mode of agentPromptModes) {
      const task = buildAgentParticipationPrompt(mode)
      const skill = mode === 'research' ? 'lean4human-auto' : 'lean4human-prove (mode=' + mode + ')'
      const header = copy.agentGoal.replace('{skill}', skill).replace('{goal}', copy[`agentGoal_${mode}`])
      assert.equal(buildGoalPrompt(task, copy).text, [
        '/goal ' + header,
        copy.agentUpdates,
        'https://github.com/the-omega-institute/lean4human-agent-skills',
      ].join('\n'))
    }
  }
})

test('single-problem writing names a proposed first author and selects one explicit publication track', () => {
  for (const copy of [en, zh]) {
    for (const mode of ['paper', 'doi'] as const) {
      for (const authorship of [undefined, 'joint', 'individual'] as const) {
        const choice = { mode, authorship }
        const topic = { skill: 'lean4human-prove', goal: 'target', paper: choice, site: 'https://just-for-staging.lean4human.org' } as const
        const { text } = buildGoalPrompt(topic, copy)
        assert.ok(text.includes('authorship=' + (authorship ?? 'joint')))
        assert.match(text, /第一作者|first author/i)
        assert.match(text, /The Omega Institute/)
        assert.match(text, /ChronoAI Pte\. Ltd\./)
        assert.ok(text.includes(copy.agentChosenProblem))
        assert.ok(text.includes(copy.agentTaskTerms))
        assert.match(text, /不重复询问|without asking again/i)
        assert.match(text, /用户使用 Agent|user used agents/i)
        assert.match(text, /仅记录.*讨论|only record.*discussion/i)
        assert.match(text, /全自动|fully automated/i)
        assert.match(text, /docs\/layer-mathesis\/manuscript\/note\.tex/)
        assert.doesNotMatch(text, /委托|commissioning|user chose this problem|用户自己选定了本题/i)
        assert.doesNotMatch(text, /mode=submit|compute_support/)
        if (authorship === 'individual') assert.match(text, /个人账号|personal account/i)
        else assert.match(text, /公司授权代表|authorized company representative/i)
        if (mode === 'paper') assert.doesNotMatch(text, /mode=preview/)
      }
    }
  }
})

test('only the requested topic task receives the selected byline and DOI preview', () => {
  for (const copy of [en, zh]) {
    for (const orcidSource of ['manual', 'linked', 'none'] as const) {
      const orcid = orcidSource === 'none' ? null : '0000-0002-1825-0097'
      const authorName = orcidSource === 'manual' ? '' : '王 "Ada" León'
      const preferences = { authorName, orcidSource, orcid, revision: 9746, subject: 'private-key' }
      for (const mode of ['paper', 'doi'] as const) {
        const { text } = buildGoalPrompt({
          skill: 'lean4human-prove', goal: 'target', site: 'https://lean4human.org', paper: { ...preferences, mode },
        }, copy)
        assert.doesNotMatch(text, /private-key|9746|mode=submit/)
        assert.ok(text.split('\n').includes(JSON.stringify({ authorName, orcidSource, orcid })))
        assert.equal(text.includes('mode=preview'), mode === 'doi')
        assert.match(text, /ORCID/)
        if (mode === 'paper') assert.doesNotMatch(text, /lean4human-paper-archive/)
        else {
          for (const file of ['solution-paper-', 'paper.pdf', 'source.zip', 'manifest.json']) assert.ok(text.includes(file))
          assert.ok(text.includes(copy.agentDoiHandoff))
        }
      }
    }
  }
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
    assert.equal(buildGoalPrompt({ ...research, details: 'Custom task' }, copy).cmaHref, undefined)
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
