import assert from 'node:assert/strict'
import test from 'node:test'
import en from './messages/en/home.json' with { type: 'json' }
import zh from './messages/zh/home.json' with { type: 'json' }
import {
  agentPromptModes, buildAgentParticipationPrompt, buildGoalPrompt, canonicalSiteUrl,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt, nominationPrompt,
} from './agentPrompt.ts'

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

test('home preserves three lines and bounds autonomous research without changing single tasks', () => {
  for (const copy of [en, zh]) {
    for (const mode of agentPromptModes) {
      const task = buildAgentParticipationPrompt(mode)
      const skill = mode === 'research' ? 'lean4human-auto' : 'lean4human-prove (mode=' + mode + ')'
      const goal = mode === 'research'
        ? [copy.agentGoal_research, copy.agentPrivate, copy.agentReview, canonicalSiteUrl(copy.agentAgreementPath)].join(' ')
        : copy[`agentGoal_${mode}`]
      const header = copy.agentGoal.replace('{skill}', skill).replace('{goal}', goal)
      assert.equal(buildGoalPrompt(task, copy).text, [
        '/goal ' + header,
        copy.agentUpdates,
        'https://github.com/the-omega-institute/lean4human-agent-skills',
      ].join('\n'))
    }
  }
})

test('extra account data cannot change public goals or reach the clipboard', () => {
  for (const copy of [en, zh]) {
    const task = { skill: 'lean4human-prove', goal: 'target', argument: 'mode=auto', details: 'Test problem' } as const
    const original = buildGoalPrompt(task, copy)
    for (const paper of [undefined, null, { mode: 'doi', authorName: 'Private', orcidSource: 'manual', orcid: '0000-0002-1825-0097' }]) {
      const input = { ...task, paper }
      assert.deepEqual(buildGoalPrompt(input, copy), original)
    }
  }
})

test('only the autonomous research goal offers manual paste into a blank CMA session', () => {
  const research = buildAgentParticipationPrompt('research')
  for (const copy of [en, zh]) {
    const { cmaHref } = buildGoalPrompt(research, copy)
    assert.ok(cmaHref)
    assert.equal(cmaHref, 'https://cma.nyxid.ai/')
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

test('a direct continuous mandate names permitted actions without inheriting account state', () => {
  const site = 'https://example.org'
  for (const copy of [en, zh]) {
    const task = { ...buildAgentParticipationPrompt('research'), site, route: 'direct' } as const
    const goal = buildGoalPrompt({ ...task, delivery: 'archive' }, copy)
    assert.ok(goal.text.includes(site + copy.agentAgreementPath))
    assert.equal(goal.cmaHref, 'https://cma.nyxid.ai/')
    for (const requirement of [/我授权你|I authorize you/, /仅用 GitHub|GitHub only/,
      /下一项|next task/, /Lean 4/, /CC BY 4\.0/, /The Omega Institute/, /Zenodo/, /DOI/,
      /指定的署名|byline I specify/, /定稿|final version/]) assert.match(goal.text, requirement)
    assert.doesNotMatch(goal.text, /不授予权限|我已一次授权|交集|grants no rights|current mandate|research,|\{scopes\}|NyxID|原站|marker|归档标记/)
    const privateOnly = buildGoalPrompt({ ...task, delivery: 'draft' }, copy)
    assert.match(privateOnly.text, /私稿|private drafts/)
    assert.doesNotMatch(privateOnly.text, /CC BY|The Omega|Zenodo|DOI/)
    assert.deepEqual(buildGoalPrompt(task, copy), privateOnly)
    const proof = buildGoalPrompt({ ...task, delivery: 'proof' }, copy)
    assert.match(proof.text, /paper=lean/)
    assert.doesNotMatch(proof.text, /指定的署名|byline I specify|The Omega|Zenodo|DOI/)
    const paper = buildGoalPrompt({ ...task, delivery: 'paper' }, copy)
    assert.match(paper.text, /指定的署名|byline I specify/)
    assert.doesNotMatch(paper.text, /The Omega|Zenodo|DOI/)
    const joint = buildGoalPrompt({ ...task, delivery: 'joint' }, copy)
    assert.match(joint.text, /The Omega Institute/)
    assert.doesNotMatch(joint.text, /Zenodo|DOI/)
    const stale = { ...task, delivery: 'archive', researchScopes: [] } as const
    assert.doesNotMatch(buildGoalPrompt(stale, copy).text, /CC BY|Zenodo|DOI/)
  }
})

test('private defaults and portal-only goals preserve narrower uses without scope codes', () => {
  for (const copy of [en, zh]) {
    const task = buildAgentParticipationPrompt('research')
    const basic = buildGoalPrompt(task, copy)
    const verified = buildGoalPrompt({ ...task, researchScopes: ['research', 'inventory'] }, copy)
    assert.match(basic.text, /私稿|private drafts/)
    assert.doesNotMatch(basic.text, /inventory|已授权/)
    assert.match(verified.text, /提交成果清单|submit inventories/i)
    assert.doesNotMatch(verified.text, /research, inventory|The Omega|Zenodo|DOI/)
    for (const goal of [basic, verified]) {
      assert.match(goal.text, /#contribution-terms/)
      assert.match(goal.text, /站内|site account/i)
      assert.doesNotMatch(goal.cmaHref ?? '', /triggers/)
    }
  }
})

test('a fresh GitHub-only request is a single pass on the original site, independent of personal settings', () => {
  const site = 'https://just-for-staging.lean4human.org'
  for (const copy of [en, zh]) {
    const task = { ...buildAgentParticipationPrompt('research'), route: 'github', site } as const
    const goal = buildGoalPrompt(task, copy)
    assert.equal(goal.cmaHref, 'https://cma.nyxid.ai/')
    assert.equal(goal.text.split('\n').length, 3)
    assert.ok(goal.text.includes(site + copy.agentAgreementPath))
    assert.match(goal.text, /^\/goal .*lean4human-auto.*(仅用 GitHub|GitHub only)/)
    assert.match(goal.text, /一轮|one pass/i)
    assert.doesNotMatch(goal.text, /下一项|next task|consentRevision|triggers|subject|ORCID|@/)
    for (const rule of [/CC BY 4\.0/, /实际贡献|actual contributions/i, /撤回|withdraw/i, /恢复|resum/i,
      /原 PR|original PR/, /私稿|private draft/i, /逐版|per.edition/i, /标记|marker/i, /DOI/, /NyxID/]) {
      assert.match(goal.text, rule)
    }
    const extra = { ...task, subject: 'my-secret-id', revision: 8, paper: { authorName: 'Private Name', orcid: '0000-0002-1825-0097' } }
    assert.deepEqual(buildGoalPrompt(extra, copy), goal)
    for (const researchScopes of [[], ['research'], ['research', 'proof']] as const) {
      assert.deepEqual(buildGoalPrompt({ ...task, researchScopes }, copy),
        buildGoalPrompt({ ...buildAgentParticipationPrompt('research'), site, researchScopes }, copy))
    }
    const privateGoal = buildGoalPrompt({ ...task, route: 'private' }, copy)
    assert.ok(privateGoal.text.includes(copy.agentPrivate))
    assert.doesNotMatch(privateGoal.text, /仅用 GitHub|GitHub only|下一项|next task/i)
  }
})

test('one-problem instructions preserve the requested topic and signed limits without triggering another task', () => {
  for (const copy of [en, zh]) {
    for (const mode of ['auto', 'formalize', 'open'] as const) {
      const task = { ...buildAgentParticipationPrompt(mode), site: 'https://test.invalid' }
      const guest = buildGoalPrompt({ ...task, route: 'github' }, copy)
      assert.ok(guest.text.includes('mode=' + mode))
      assert.ok(guest.text.includes(task.site + copy.agentAgreementPath))
      assert.match(guest.text, /仅用 GitHub|GitHub only/)
      assert.doesNotMatch(guest.text, /lean4human-auto|下一项|next task/)
      assert.equal(guest.cmaHref, undefined)
      if (mode === 'formalize') {
        assert.match(guest.text, /paper=lean/)
        assert.doesNotMatch(guest.text, /DOI/)
      }
      const signed = buildGoalPrompt({ ...task, route: 'account' }, copy)
      assert.match(signed.text, /撤回|withdraw/i)
      assert.doesNotMatch(signed.text, /仅用 GitHub|GitHub only/)
    }
  }
})
