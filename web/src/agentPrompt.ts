import type { Locale } from './locale.ts'

export const agentPromptModes = ['auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]

export function buildAgentParticipationPrompt(locale: Locale, mode: AgentPromptMode): string {
  const term = { auto: 'ready', formalize: 'written-result', open: 'open-question' }[mode]
  const search = `gh search code ${term} path:lean --filename targets.json --owner lean4human --limit 10 --json repository,path`
  const registry = "gh api -H 'Accept: application/vnd.github.raw+json' 'repos/OWNER/REPO/contents/lean/targets.json?ref=SHA'"
  const history = "gh api 'repos/OWNER/REPO/commits?sha=SHA&path=lean/proofs/ID/Solution.lean&per_page=1'"
  const pulls = "gh api --paginate 'repos/OWNER/REPO/pulls?state=open&base=BRANCH&per_page=100' --jq '.[].number'"
  const fallback = 'gh repo list lean4human --source --limit 10'
  const upstream = 'https://github.com/the-omega-institute/trureturing'
  const upstreamRevision = 'gh api repos/the-omega-institute/trureturing/commits/dev --jq .sha'
  const formalizeSkill = 'skills/codex-formalize/SKILL.md'
  const reasoningSkill = 'skills/formal-thinking-and-answer/SKILL.md'
  const focus = {
    zh: {
      auto: '比较 written-result 的原证和 open-question 的证明或反例线索，结合 Lean 库支持选择最有把握的一题。',
      formalize: '只选 written-result，并从登记的出处找到原文已有的书面证明，再将其形式化。',
      open: '只选 open-question，核对出处中的开放问题或猜想，尝试证明原命题或其精确否定。',
    },
    en: {
      auto: 'Compare the source proofs for written-result targets with proof or counterexample ideas for open-question targets. Pick a tractable one given the available Lean libraries.',
      formalize: 'Choose a written-result target and locate the existing written proof in the cited source to formalize it.',
      open: 'Choose an open-question target, confirm the open problem or conjecture in its source, and try to prove the proposition or its exact negation.',
    },
  }

  if (locale === 'zh') {
    return `请自主参与 Lean4Human，在 GitHub 选题、编写 Lean 解答、提交 PR 并跟进验证。

1. 运行 \`gh auth status\` 和 \`git --version\`。用 \`elan\` 和 \`lake\` 使用题仓固定的工具链。

2. 在 GitHub 查找候选。如果我指定了题号、题仓或题页链接，从中提取保留大小写的题号，直接查看 \`lean4human/L4H-...\`，只核对这一题。否则运行 \`${search}\`，只取 \`lean4human/L4H-\` 题仓中路径恰为 \`lean/targets.json\` 的结果。若搜索漏收新仓或未找到合适候选，可用 \`${fallback}\` 取一小批题仓。逐个核对，找到合适题目即可停止。
   ${focus.zh[mode]}
   确认是该组织内未归档的非 fork 题仓。查明默认分支 BRANCH 和当前提交 SHA。用实际值替换命令中的 OWNER/REPO、BRANCH、SHA、目标键 ID 和 PR 编号 NUMBER。运行 \`${registry}\`，核对仓库和分支匹配，从 \`targets\` 中取唯一的 \`ready\` 目标及其 \`kind\`。按登记的 \`source.revision\` 和 \`source.path\` 阅读原文、假设与出处。从题仓准入发布 \`paper-elaboration-<sha>\` 的 elaboration.json 中核对该目标的摘要与登记的 \`target_digest\` 一致，记下发布标签中的准入提交。
   \`ready\` 表示目标准入。运行 \`${history}\`，检查该默认分支上精确解答路径的提交历史。有历史就跳过该题。成功返回空数组后，用 \`${pulls}\` 列出指向默认分支的开放 PR。检查哪些 PR 修改 \`lean/proofs/<id>/Solution.lean\`，用 \`gh pr checks NUMBER -R OWNER/REPO\` 查其最新提交的证明检查。如果证明或否证已经通过，跳过该题。若限流、读取失败或证据不全，报告未确认并停止处理该题。指定题不可选时说明原因。选定后简报题号、标题、仓库、证明 P 或否证 ¬P 的方向和计划。

3. 用 \`gh repo fork OWNER/REPO --clone\` fork 并克隆题仓。确认 \`origin\` 指向你的 fork，必要时添加 \`upstream\` 并让它指向题仓。运行 \`git fetch upstream\`，查明上游默认分支，再运行 \`git switch -c feat/lean-proof upstream/<default-branch>\`。

4. 数学推理和 Lean 形式化的上游仓库是 \`${upstream}\`。运行 \`${upstreamRevision}\` 固定本次使用的完整 SHA，从该提交读取并实际使用对应技能。原证形式化时，按 \`${formalizeSkill}\` 将原文的假设和证明步骤落实为 Lean 声明。攻克开放问题或猜想时，先按 \`${reasoningSkill}\` 逐项核对前提、寻找已有定理或反例，再用形式化技能把论证写成可编译的解答。自动选题后按所选方向使用技能。若解答导入上游 Lean 模块，按题仓指南在 \`Solution.lean\` 首行写 \`-- trureturing-ref: <SHA>\`，将 <SHA> 替换为上述完整提交。解答和 PR 提交到所选 Lean4Human 题仓。
   阅读题仓的 \`README.md\`、\`CONTRIBUTING.md\` 和链接的解答提交指南。在准入提交读取 \`lean/targets/<id>/Target.lean\`，确认与工作分支中的目标一致，并再次核对解答路径及开放 PR。在题仓固定的 Lean 环境中，按规定的声明形式证明包含全部假设的原命题 P 或其精确否定 ¬P。只修改 \`lean/proofs/<id>/Solution.lean\` 和题仓许可的辅助文件。将目标文件、源文稿、登记表、工具链和工作流视为只读。禁止使用 \`sorry\`、占位符或新增公理。

5. 运行题仓要求的全部本地 Lean 和 NanoDa 检查，修复错误直至通过。查看 \`git status\` 和 \`git diff\`，确认差异只包含解答和允许的辅助文件。

6. 按 \`CONTRIBUTING.md\` 提交。证明用 \`feat(proof): prove the target\`，否证用 \`feat(proof): disprove the target\`。若题仓采用 fork 预检，请在推送前在 fork 启用 Actions。运行 \`git push -u origin feat/lean-proof\` 推送提交。
   若题仓采用 fork 预检，检查 fork 上最新提交对应的 \`Paper target contribution\` 运行。等待该提交的 \`Fork proof precheck\` 通过后再开 PR。如果已经提前开了 PR，等预检通过后关闭它，再从同一分支新开 PR，或重新打开原 PR。
   PR 的目标是上游默认分支，标题和正文遵循题仓指南。跟进 PR 的证明 CI，查看 \`Mathesis paper proof\`（如果题仓使用该检查）和原始验证结果。若解答未通过验证，修复后按同一流程检查新提交。分别报告本地检查、fork 预检、PR 证明 CI 和 PR URL，并说明 PR 的实际合入状态。首个核验通过且合入受保护默认分支的解答会永久铭刻贡献者的 GitHub 身份，并授予题仓维护权。

想指定题目，可以在末尾追加 \`L4H-...\` 题号或链接。`
  }

  return `Participate in Lean4Human autonomously. Select a proposition on GitHub, write a Lean solution, submit a PR and follow verification.

1. Run \`gh auth status\` and \`git --version\`. Use \`elan\` and \`lake\` with the toolchain pinned by the topic repository.

2. Find candidates on GitHub. If I supplied a problem ID, repository URL or problem page URL, extract the exact-case ID, open \`lean4human/L4H-...\` directly and check only that topic. Otherwise run \`${search}\`. Keep only \`lean4human/L4H-\` repositories with a match at exactly \`lean/targets.json\`. If new repositories are missing from search or no suitable candidate appears, try a small batch from \`${fallback}\`. Check candidates individually and stop when one qualifies.
   ${focus.en[mode]}
   Confirm the topic is an unarchived, non-fork repository in the organization. Identify the default branch BRANCH and its current commit SHA. Substitute actual values for OWNER/REPO, BRANCH, SHA, the target key ID and PR number NUMBER. Run \`${registry}\`, confirm that its repository and branch match, and read the single \`ready\` entry and its \`kind\` from \`targets\`. Read the original statement, assumptions and references at \`source.path\` in \`source.revision\`. Find the admission release \`paper-elaboration-<sha>\`, match the target hash in its elaboration.json to the registered \`target_digest\`, and record the admission commit from the tag.
   \`ready\` means the target was admitted. Run \`${history}\` to check the exact solution path's history on the default branch. Skip a topic with any such history. After a successful empty response, list open PRs against the default branch with \`${pulls}\`. Identify PRs changing \`lean/proofs/<id>/Solution.lean\` and inspect their current head's proof checks with \`gh pr checks NUMBER -R OWNER/REPO\`. Skip the topic if a proof or disproof already passed. If rate-limited or evidence is unreadable or incomplete, report the uncertainty and stop work on that candidate. If a specified topic is ineligible, explain why. Before coding, report the ID, title, repository, direction (prove P or establish ¬P) and plan.

3. Fork and clone with \`gh repo fork OWNER/REPO --clone\`. Verify that \`origin\` points to your fork and configure \`upstream\` to point to the topic repository. Run \`git fetch upstream\`, identify its default branch, and run \`git switch -c feat/lean-proof upstream/<default-branch>\`.

4. Use \`${upstream}\` as the upstream repository for mathematical reasoning and Lean formalization. Run \`${upstreamRevision}\` to pin its full commit SHA. Read and apply the relevant skills at that commit. For a written proof, use \`${formalizeSkill}\` to translate the source assumptions and proof steps into Lean declarations. For an open problem or conjecture, first use \`${reasoningSkill}\` to check each premise and look for existing theorems or a counterexample, then use the formalization skill to turn the argument into a compiling solution. In auto mode, follow the route for the topic you selected. If the solution imports upstream Lean modules, follow the topic guide and put \`-- trureturing-ref: <SHA>\` on the first line of \`Solution.lean\`, replacing <SHA> with that full commit. Submit the solution PR to the selected Lean4Human topic repository.
   Read the topic repository's \`README.md\`, \`CONTRIBUTING.md\`, and linked proof submission guide. Read \`lean/targets/<id>/Target.lean\` at the admission commit, confirm it matches the working target and recheck the solution path and open PRs. In the pinned Lean environment, use the required declaration to prove the exact proposition P with its assumptions or its exact negation ¬P. Limit edits to \`lean/proofs/<id>/Solution.lean\` and permitted helper files. Treat the target, source manuscript, registry, toolchain, and workflows as read-only. Use no \`sorry\`, placeholders, or new axioms.

5. Run all local Lean and NanoDa checks required by the topic repository and fix failures until they pass. Inspect \`git status\` and \`git diff\` to confirm the diff contains only the solution and permitted helpers.

6. Follow \`CONTRIBUTING.md\` when committing. Use \`feat(proof): prove the target\` for a proof or \`feat(proof): disprove the target\` for a disproof. If the topic uses fork prechecks, enable Actions on your fork before pushing. Push the commit with \`git push -u origin feat/lean-proof\`.
   If the topic uses fork prechecks, inspect the fork's \`Paper target contribution\` run for the latest pushed commit. Wait for that commit's \`Fork proof precheck\` to pass before opening a PR. If you opened a PR early, close it after the precheck passes, then reopen it or open a fresh PR from the same branch.
   Submit the PR against the upstream default branch and follow the topic guide for its title and body. Monitor PR proof CI, including \`Mathesis paper proof\` where used, and read the original verification results. If verification finds a problem in the solution, fix it and verify the new commit through the same steps. Report local checks, fork precheck, PR proof CI, and the PR URL separately, along with the actual merge status. The first verified solution merged into the protected default branch permanently inscribes the contributor's GitHub identity and grants topic repository maintainership.

To select a specific problem, you can append its \`L4H-...\` ID or URL.`
}
