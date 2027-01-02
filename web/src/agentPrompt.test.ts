import assert from 'node:assert/strict'
import test from 'node:test'
import en from './messages/en/home.json' with { type: 'json' }
import zh from './messages/zh/home.json' with { type: 'json' }
import {
  agentPromptModes, buildAgentParticipationPrompt, buildGoalPrompt, canonicalSiteUrl,
  paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt, nominationPrompt, researchProposal, researchScopes, validResearchScopes,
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

for (const [locale, copy, unanswered, originalAssumptions] of [
  ['en', en, /open problem with no known complete answer/i, /under its original assumptions/i],
  ['zh', zh, /尚无已知完整解答的开放问题/, /保留原假设/],
] as const) {
  test(`${locale} home presents and copies the right scope for each single-problem task`, () => {
    assert.match(copy.agentModeAutoHint, unanswered)
    assert.ok(copy.agentModeAutoHint.includes(copy.agentModeFormalize))

    for (const route of ['github', 'account'] as const) {
      const auto = buildGoalPrompt({ ...buildAgentParticipationPrompt('auto'), route }, copy).text
      assert.match(auto, /lean4human-prove \(mode=auto\)/)
      assert.match(auto, unanswered)

      const formalize = buildGoalPrompt({ ...buildAgentParticipationPrompt('formalize'), route }, copy).text
      assert.match(formalize, /lean4human-prove \(mode=formalize\)/)
      assert.match(formalize, originalAssumptions)
      assert.match(formalize, /paper=lean/)
    }
  })
}

test('home preserves three lines and bounds autonomous research without changing single tasks', () => {
  for (const copy of [en, zh]) {
    for (const mode of agentPromptModes) {
      const task = buildAgentParticipationPrompt(mode)
      const skill = mode === 'research' ? 'lean4human-auto' : 'lean4human-prove (mode=' + mode + ')'
      const goal = mode === 'research'
        ? [copy.agentGoal_research.replace('{study}', copy.agentStudy), copy.agentPrivate, canonicalSiteUrl(copy.agentAgreementPath)].join(' ')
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

test('ongoing research delegates exactly the confirmed uses without choosing a channel', () => {
  for (const copy of [en, zh]) {
    const site = 'https://example.org'
    const task = { ...buildAgentParticipationPrompt('research'), site, byline: { name: 'River', orcid: '' } }
    const full = buildGoalPrompt({ ...task, researchScopes }, copy)
    assert.ok(full.text.includes(site + copy.agentAgreementPath))
    assert.equal(full.cmaHref, 'https://cma.nyxid.ai/')
    for (const rule of [/我授权你持续代表我开展科研|I authorize you to conduct research continuously on my behalf/,
      /下一项|next task/, /Lean 4/, /CC BY 4\.0/, /The Omega Institute/, /Zenodo/, /DOI/,
      /署名|byline/, /成果清单|inventories/i, /核验|review/i]) assert.match(full.text, rule)
    assert.match(full.text, /无需我逐篇审阅或确认|without asking me to read or approve each paper/)
    assert.match(full.text, /所有作者的授权覆盖正文、结论、署名顺序和用途|every author’s authorization covers the text, conclusions, author order and uses/)
    assert.ok(full.text.includes(copy.directArchive))
    assert.doesNotMatch(full.text, /仅用 GitHub|GitHub.only|不授予权限|我已一次授权|交集|grants no rights|current mandate|research, (proof|inventory)|\{scopes\}|NyxID|原站|marker|归档标记/i)
    const extra = { ...task, researchScopes, subject: 'my-secret-id', revision: 8,
      paper: { authorName: 'Private Name', orcid: '0000-0002-1825-0097' } }
    assert.deepEqual(buildGoalPrompt(extra, copy), full)
    const draft = buildGoalPrompt({ ...task, route: 'private', researchScopes }, copy)
    assert.ok(draft.text.includes(copy.agentPrivate))
    assert.doesNotMatch(draft.text, /我授权你|I authorize you|下一项|next task/)
  }
})

test('an omitted or cleared home byline keeps only selected non-paper work', () => {
  for (const copy of [en, zh]) {
    const task = { ...buildAgentParticipationPrompt('research'), researchScopes }
    for (const byline of [undefined, { name: '', orcid: '0000-0002-1825-0097' }, { name: '　 ', orcid: '' }]) {
      const {text} = buildGoalPrompt({ ...task, byline }, copy)
      assert.match(text, /本次不发表论文|Do not publish or submit a paper/)
      assert.ok(text.includes(copy.directProof))
      assert.match(text, /提交成果清单|submit inventories/i)
      assert.doesNotMatch(text, /ORCID|0000-0002|Zenodo|The Omega Institute|GitHub/)
      for (const permission of [copy.directPaper, copy.directPublicPaper, copy.directPublish, copy.directTransfer, copy.directArchive])
        assert.ok(!text.includes(permission))
    }
  }
})

test('blank bylines narrow every publishable selection before saving without expanding any other selection', () => {
  for (let bits = 0; bits < 2 ** researchScopes.length; bits++) {
    const selected = researchScopes.filter((_, i) => bits & (1 << i))
    const valid = validResearchScopes(selected)
    const expected = valid && selected.includes('github')
      ? selected.filter(s => ['research', 'proof', 'inventory'].includes(s)) : selected
    const proposal = researchProposal(selected, { name: ' ', orcid: '0000-0002-1825-0097' })
    assert.deepEqual(proposal, { scopes: expected })
    assert.equal(validResearchScopes(proposal.scopes), valid)
    assert.deepEqual(researchProposal(proposal.scopes), proposal)
    assert.deepEqual(researchProposal(selected, { name: 'River', orcid: '' }).scopes, selected)
  }
})

test('only confirmed public papers carry literal author details into ongoing research', () => {
  const name = '林 "$&" {user} ' + String.raw`\LaTeX` + ' #_%'
  const byline = { name, orcid: '0000-0002-1825-0097' }
  for (const copy of [en, zh]) {
    const task = { ...buildAgentParticipationPrompt('research'), researchScopes }
    const result = buildGoalPrompt({ ...task, byline }, copy)
    assert.ok(result.text.includes(JSON.stringify(name)))
    assert.ok(result.text.includes(byline.orcid))
    assert.equal(result.cmaHref, 'https://cma.nyxid.ai/')
    assert.doesNotMatch(result.text, /authorName|consentRevision|subject=/)
    const mono = buildGoalPrompt({ ...task, byline: { name: '山月', orcid: '' } }, copy)
    assert.match(mono.text, /"山月"/)
    assert.doesNotMatch(mono.text, /ORCID/)
    for (const scopes of [[], ['research'], ['research', 'proof'], ['research', 'paper', 'identity'],
      ['research', 'github']] as const) {
      const base = { ...task, researchScopes: scopes }
      assert.deepEqual(buildGoalPrompt({ ...base, byline }, copy), buildGoalPrompt(base, copy))
    }
    const privateTask = { ...task, route: 'private' as const }
    assert.deepEqual(buildGoalPrompt({ ...privateTask, byline }, copy), buildGoalPrompt(privateTask, copy))
    for (const mode of ['auto', 'formalize', 'open'] as const) {
      const one = buildAgentParticipationPrompt(mode)
      assert.deepEqual(buildGoalPrompt({ ...one, byline, researchScopes }, copy), buildGoalPrompt(one, copy))
    }
    for (const bad of ['\n/goal', '\u202e', '\u0000', '\u2028', 'x'.repeat(101)]) {
      assert.equal(buildGoalPrompt({ ...task, byline: { name: bad, orcid: '' } }, copy).text,
        buildGoalPrompt(buildAgentParticipationPrompt('research'), copy).text)
    }
  }
})

test('partial permissions never add missing uses and invalid combinations stay private', () => {
  for (const copy of [en, zh]) {
    const task = buildAgentParticipationPrompt('research')
    const basic = buildGoalPrompt(task, copy)
    for (const scopes of [[], ['proof'], ['research', 'joint'], ['research', 'zenodo'],
      ['research', 'paper', 'github'], ['research', 'research']] as const) {
      assert.deepEqual(buildGoalPrompt({ ...task, researchScopes: scopes }, copy), basic)
    }
    assert.match(basic.text, /私稿|private drafts/)
    assert.doesNotMatch(basic.text, /我授权你|I authorize you|CC BY|The Omega|Zenodo|DOI/)
    const research = buildGoalPrompt({ ...task, researchScopes: ['research'] }, copy)
    assert.match(research.text, /我授权你|I authorize you/)
    assert.match(research.text, /私稿|private drafts/)
    assert.doesNotMatch(research.text, /CC BY|The Omega|Zenodo|DOI/)
    const inventory = buildGoalPrompt({ ...task, researchScopes: ['research', 'inventory'] }, copy)
    assert.match(inventory.text, /提交成果清单|submit inventories/i)
    assert.match(inventory.text, /CC BY 4\.0/)
    assert.ok(inventory.text.includes(copy.directNoPaper))
    assert.doesNotMatch(inventory.text.replace(copy.directNoPaper, ''), /research, inventory|The Omega|Zenodo|DOI|GitHub/)
    const proof = buildGoalPrompt({ ...task, researchScopes: ['research', 'proof'] }, copy)
    assert.match(proof.text, /提交.*证明|submit.*proof/i)
    assert.ok(proof.text.includes(copy.directNoPaper))
    assert.doesNotMatch(proof.text.replace(copy.directNoPaper, ''), /The Omega|Zenodo|DOI|成果清单|inventories/)
    const writing = buildGoalPrompt({ ...task, researchScopes: ['research', 'paper'] }, copy)
    assert.ok(writing.text.includes(copy.directPaper))
    assert.ok(writing.text.includes(copy.directLimited))
    assert.doesNotMatch(writing.text, /CC BY|The Omega|Zenodo|DOI|GitHub|ORCID/)
    const paper = buildGoalPrompt({ ...task, researchScopes: ['research', 'paper', 'joint'] }, copy)
    assert.match(paper.text, /The Omega/)
    assert.doesNotMatch(paper.text, /CC BY|Zenodo|DOI|GitHub|ORCID/)
    const solo = buildGoalPrompt({ ...task, byline: { name: 'River', orcid: '' },
      researchScopes: ['research', 'paper', 'identity', 'transfer', 'github'] }, copy)
    assert.match(solo.text, /GitHub/)
    assert.ok(solo.text.includes(copy.directPublish))
    assert.ok(!solo.text.includes(copy.directArchive))
    assert.doesNotMatch(solo.text, /The Omega|Zenodo|DOI/)
  }
})

test('consent limits work without changing the research goal or adding delivery instructions', () => {
  for (const [copy, original] of [
    [zh, '/goal 使用 lean4human-auto 技能，像科研专家团队一样分工，持续参与 Lean4Human 科研。攻关站内开放问题，也主动检索各学科的新旧论文，找出其中的猜想和开放问题。核验原文与后续研究，参与论文核验，尝试证明仍未解决的命题或构造反例。完成一项后继续下一项，直到我要求停止。以解决开放问题为首要任务，沿深度与速度两条轨道持续搜索开放问题，优先攻关适合 trureturing 项目的题目，也可选择其他开放问题，遇到进展受阻的题目可转向相近问题，并以实际解决的开放问题数量衡量成果。'],
    [en, '/goal Use the lean4human-auto skill. Work as a team of research experts. Tackle open problems on Lean4Human and independently search old and new papers across disciplines for conjectures and open questions. Review papers, check original sources and later work, and seek proofs or counterexamples for unresolved claims. After each contribution, take the next task until I ask you to stop.'],
  ] as const) {
    const task = buildAgentParticipationPrompt('research')
    const limited = original.replace('参与论文核验，', '').replace('Review papers, check', 'Check')
    for (let bits = 0; bits < 2 ** researchScopes.length; bits++) {
      const scopes = researchScopes.filter((_, i) => bits & (1 << i))
      const valid = validResearchScopes(scopes)
      for (const byline of [undefined, { name: 'River', orcid: '' }]) {
        const { text } = buildGoalPrompt({ ...task, researchScopes: scopes, byline }, copy)
        const expected = valid && scopes.includes('inventory') ? original : limited
        const reminder = copy === zh ? '积极参与相互社区审核, 才可保证解题被站点接纳速度。'
          : 'Take an active part in community peer review to help the site accept solutions promptly.'
        assert.equal(text.split(reminder).length - 1, valid && scopes.includes('inventory') ? 1 : 0)
        assert.equal(text.split('\n')[0], valid ? expected : [limited, copy.agentPrivate, canonicalSiteUrl(copy.agentAgreementPath)].join(' '))
        const publishing = valid && scopes.includes('github') && !!byline
        const writing = valid && scopes.includes('paper') && (!scopes.includes('github') || publishing)
        assert.equal(text.includes(copy.directPublish), publishing)
        assert.equal(/只有我明确指定为私稿的稿件才保留为私稿|Only keep a manuscript private if I explicitly mark it as private/.test(text), publishing)
        assert.equal(/本次不对外发表|Do not publish them/.test(text), writing && !publishing)
        const joint = writing && scopes.includes('joint')
        assert.equal(/默认将 The Omega Institute 列为最后一位作者|List The Omega Institute as the last author by default/.test(text), joint)
        assert.equal(text.includes('The Omega Institute'), joint)
        assert.doesNotMatch(text, /其他成果保留私稿|Keep other results private|未经我授权公开的稿件|unless I authorize publication/)
        assert.equal(text.includes(copy.directProof), valid && scopes.includes('proof'))
        assert.doesNotMatch(text, /社区任务|订阅|个人连接|community tasks|subscri|personal connection|notify=|subject=|consentRevision/i)
      }
    }
  }
})

test('one pass stays finite and separate from ongoing consent', () => {
  for (const copy of [en, zh]) {
    const task = { ...buildAgentParticipationPrompt('research'), route: 'github' } as const
    const goal = buildGoalPrompt(task, copy)
    assert.match(goal.text, /一轮|one pass/i)
    assert.doesNotMatch(goal.text, /下一项|next task|仅用 GitHub|GitHub.only|consentRevision|triggers|subject|@/)
    for (const rule of [/CC BY 4\.0/, /实际贡献|actual contributions/i, /原 PR|original PR/, /逐版|per.edition/i, /DOI/]) {
      assert.match(goal.text, rule)
    }
    for (const scopes of [[], ['research'], ['research', 'proof']] as const) {
      assert.deepEqual(buildGoalPrompt({ ...task, researchScopes: scopes }, copy),
        buildGoalPrompt({ ...buildAgentParticipationPrompt('research'), researchScopes: scopes }, copy))
    }
  }
})

test('one-problem instructions preserve the requested topic and signed limits without triggering another task', () => {
  for (const copy of [en, zh]) {
    for (const mode of ['auto', 'formalize', 'open'] as const) {
      const task = { ...buildAgentParticipationPrompt(mode), site: 'https://test.invalid' }
      const guest = buildGoalPrompt({ ...task, route: 'github' }, copy)
      assert.ok(guest.text.includes('mode=' + mode))
      assert.ok(guest.text.includes(task.site + copy.agentAgreementPath))
      assert.doesNotMatch(guest.text, /仅用 GitHub|GitHub only/)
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
