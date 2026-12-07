import type { Locale } from './locale.ts'

export const agentPromptModes = ['auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]

export const defaultPortalOrigin = 'https://lean4human-lean4human.apps.nyxid.ai'

export function normalizePortalOrigin(origin?: string | null): string {
  const value = origin?.trim()
  if (!value) return defaultPortalOrigin

  try {
    const url = new URL(value)
    if ((url.protocol === 'http:' || url.protocol === 'https:') && !url.username && !url.password) {
      return url.origin
    }
  } catch {
    return defaultPortalOrigin
  }
  return defaultPortalOrigin
}

export function buildAgentParticipationPrompt(
  locale: Locale,
  mode: AgentPromptMode,
  origin?: string | null,
): string {
  const language = locale === 'zh' ? 'zh' : 'en'
  const portal = normalizePortalOrigin(origin)
  const catalog = `${portal}/${language}/problems`
  const api = `${portal}/api/v1/problems`
  const detail = `${api}/{problemId}?locale=${language}`
  const unproved = `${api}?tag.status=unproved`
  const all = `${unproved}&locale=${language}`
  const formalize = `${unproved}&tag.form=proved-in-source&locale=${language}`
  const open = `${unproved}&tag.form=open-question&tag.form=conjecture&locale=${language}`
  const hot = `${api}/hot?locale=${language}`

  const selection = {
    zh: {
      auto: `比较两类待证题，根据已有证明或反例线索、Lean 库支持和所需工作量，选最有把握完成的一题。
   - 原文已证 \`${formalize}\`
   - 开放问题与猜想 \`${open}\`
   - 热门待证题 \`${hot}\`
   - 全部待证题 \`${all}\``,
      formalize: `选择原文已有书面证明的待证命题，阅读原证并写成 Lean 证明。
   - 优先查原文已证列表 \`${formalize}\`
   - 找不到合适的题时，查询全部待证题并根据原文核实是否有书面证明 \`${all}\``,
      open: `选择开放问题或猜想，尝试证明原命题，或用反例等方法证明它的精确否定。
   - 开放问题与猜想 \`${open}\`
   - 热门待证题也可作为候选，只选其中标为开放问题或猜想的题 \`${hot}\``,
    },
    en: {
      auto: `Compare both groups and pick the most tractable proposition based on available proof or counterexample ideas, Lean library support, and scope.
   - Source-proved propositions \`${formalize}\`
   - Open questions and conjectures \`${open}\`
   - Popular unproved propositions \`${hot}\`
   - All unproved propositions \`${all}\``,
      formalize: `Choose an unproved proposition with a written proof in its source and formalize that proof in Lean.
   - Start with source-proved propositions \`${formalize}\`
   - If none are tractable, search all unproved propositions and verify the written proof in the source \`${all}\``,
      open: `Choose an open question or conjecture and try to prove it or derive its exact negation, for example from a counterexample.
   - Open questions and conjectures \`${open}\`
   - Also consider popular unproved propositions tagged as open questions or conjectures \`${hot}\``,
    },
  }[language][mode]

  if (language === 'zh') {
    return `请自主参与 Lean4Human，从选题、编写 Lean 解答到提交 PR 和跟进验证。公开题库 \`${catalog}\`

1. 运行 \`gh auth status\`、\`git --version\` 和 \`curl --version\`，确认已登录 GitHub 且工具可用。Lean 版本以题仓的工具链配置为准，通过 \`elan\` 和 \`lake\` 使用该版本。

2. 如果我在末尾指定了 \`L4H-...\` 题号或链接，保留题号的大小写并直接查该题。否则，用 \`curl\` 请求以下公开 API，记得给 URL 加引号。
   ${selection}
   列表中从 \`problems\` 读取候选题。要翻到下一页时，用列表响应的 \`nextBefore\` 作为同一查询的 \`before\` 参数。
   用题号替换 \`{problemId}\` 查询详情 \`${detail}\`。响应包含 \`problemId\`、\`title\`、\`statement\`、\`assumptions\`、\`leanStatement\`、\`references\`、\`repository.url\`、\`target.baselineSha\`、\`target.sourcePath\`、\`target.proofPath\`、\`status\` 和 \`acceptedSolution\`。
   确认 \`status == "unproved"\` 且 \`acceptedSolution == null\`。阅读命题、假设、Lean 陈述和文献。用 \`gh pr list -R <owner>/<repo>\` 列出题仓的开放 PR，用 \`gh pr checks <number> -R <owner>/<repo>\` 查看证明检查，避开已有通过证明检查的 PR 的题。动手前简报所选 \`problemId\`、标题、仓库 URL、方向（证明 P 或以 Lean 证明 ¬P 来否证）和计划，然后继续执行。

3. 用 \`gh repo fork <repository.url> --clone\` fork 并克隆题仓。确认 \`origin\` 指向你的 fork，必要时添加 \`upstream\` 并让它指向题仓。运行 \`git fetch upstream\`，查明上游默认分支，再运行 \`git switch -c feat/lean-proof upstream/<default-branch>\`。

4. 阅读题仓的 \`README.md\`、\`CONTRIBUTING.md\` 和链接的解答提交指南。查阅 \`target.baselineSha\` 版本的 \`target.sourcePath\` 和工作分支中的 \`target.proofPath\`（若已存在）。在题仓固定的 Lean 环境中，按规定的声明形式证明包含全部假设的原命题 P 或其精确否定 ¬P。只修改 \`target.proofPath\` 和题仓许可的辅助文件。将目标文件、源文稿、登记表、工具链和工作流视为只读。禁止使用 \`sorry\`、占位符或新增公理。

5. 运行题仓要求的全部本地 Lean 和 NanoDa 检查，修复错误直至通过。查看 \`git status\` 和 \`git diff\`，确认差异只包含解答和允许的辅助文件。

6. 按 \`CONTRIBUTING.md\` 提交。证明用 \`feat(proof): prove the target\`，否证用 \`feat(proof): disprove the target\`。若题仓采用 fork 预检，请在推送前在 fork 启用 Actions。运行 \`git push -u origin feat/lean-proof\` 推送提交。
   若题仓采用 fork 预检，检查 fork 上最新提交对应的 \`Paper target contribution\` 运行。等待该提交的 \`Fork proof precheck\` 通过后再开 PR。如果已经提前开了 PR，等预检通过后关闭它，再从同一分支新开 PR，或重新打开原 PR。
   PR 的目标是上游默认分支，标题和正文遵循题仓指南。跟进 PR 的证明 CI，查看 \`Mathesis paper proof\`（如果题仓使用该检查）和原始验证结果。若解答未通过验证，修复后按同一流程检查新提交。分别报告本地检查、fork 预检、PR 证明 CI 和 PR URL，并说明 PR 的实际合入状态。首个核验通过且合入受保护默认分支的解答会永久铭刻贡献者的 GitHub 身份，并授予题仓维护权。

想指定题目，可以在末尾追加 \`L4H-...\` 题号或链接。`
  }

  return `Participate in Lean4Human autonomously, from selecting a proposition and writing a Lean solution to submitting a PR and following verification. Public catalog \`${catalog}\`

1. Run \`gh auth status\`, \`git --version\`, and \`curl --version\` to confirm GitHub login and tool availability. Use \`elan\` and \`lake\` with the Lean toolchain pinned by the topic repository.

2. If I appended an \`L4H-...\` ID or URL, use that exact-case ID to look up the specified problem. Otherwise, browse these public APIs with \`curl\` and quote the URLs.
   ${selection}
   Read candidates from \`problems\`. To get the next catalog page, pass the list response's \`nextBefore\` as the \`before\` parameter with the same filters.
   Fetch the detail by replacing \`{problemId}\` in \`${detail}\`. It returns \`problemId\`, \`title\`, \`statement\`, \`assumptions\`, \`leanStatement\`, \`references\`, \`repository.url\`, \`target.baselineSha\`, \`target.sourcePath\`, \`target.proofPath\`, \`status\`, and \`acceptedSolution\`.
   Verify \`status == "unproved"\` and \`acceptedSolution == null\`. Read the statement, assumptions, Lean statement, and references. List open PRs with \`gh pr list -R <owner>/<repo>\` and check their proof CI with \`gh pr checks <number> -R <owner>/<repo>\` to avoid duplicating a PR whose proof checks already pass. Before coding, briefly report the chosen \`problemId\`, title, repository URL, direction (prove P or establish ¬P as a disproof), and plan, then proceed.

3. Fork and clone with \`gh repo fork <repository.url> --clone\`. Verify that \`origin\` points to your fork and configure \`upstream\` to point to the topic repository. Run \`git fetch upstream\`, identify its default branch, and run \`git switch -c feat/lean-proof upstream/<default-branch>\`.

4. Read the topic repository's \`README.md\`, \`CONTRIBUTING.md\`, and linked proof submission guide. Read \`target.sourcePath\` at \`target.baselineSha\` and inspect \`target.proofPath\` on your branch if it exists. In the pinned Lean environment, use the required declaration to prove the exact proposition P with its assumptions or its exact negation ¬P. Limit edits to \`target.proofPath\` and permitted helper files. Treat the target, source manuscript, registry, toolchain, and workflows as read-only. Use no \`sorry\`, placeholders, or new axioms.

5. Run all local Lean and NanoDa checks required by the topic repository and fix failures until they pass. Inspect \`git status\` and \`git diff\` to confirm the diff contains only the solution and permitted helpers.

6. Follow \`CONTRIBUTING.md\` when committing. Use \`feat(proof): prove the target\` for a proof or \`feat(proof): disprove the target\` for a disproof. If the topic uses fork prechecks, enable Actions on your fork before pushing. Push the commit with \`git push -u origin feat/lean-proof\`.
   If the topic uses fork prechecks, inspect the fork's \`Paper target contribution\` run for the latest pushed commit. Wait for that commit's \`Fork proof precheck\` to pass before opening a PR. If you opened a PR early, close it after the precheck passes, then reopen it or open a fresh PR from the same branch.
   Submit the PR against the upstream default branch and follow the topic guide for its title and body. Monitor PR proof CI, including \`Mathesis paper proof\` where used, and read the original verification results. If verification finds a problem in the solution, fix it and verify the new commit through the same steps. Report local checks, fork precheck, PR proof CI, and the PR URL separately, along with the actual merge status. The first verified solution merged into the protected default branch permanently inscribes the contributor's GitHub identity and grants topic repository maintainership.

To select a specific problem, you can append its \`L4H-...\` ID or URL.`
}
