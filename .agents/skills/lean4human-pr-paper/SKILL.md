---
name: lean4human-pr-paper
description: 为一题的 Lean 证明或否证写可编译的 paper/note.tex。按用户选择随解答提同一 PR，或在首解合入后向同一题仓另开仅改此文件的 PR。仅写作、预览或测试时保留本地稿。
---

# 给题仓的解答写论文

只处理用户指定或本次单题任务选中的一题。默认只解题。先确认写作语言、署名和公开范围。只授权写作、预览或测试时，保留私有稿并返回路径。公开交稿仅指把源码提交到这道题的 GitHub 仓库。禁止把新论文交在 PR 正文、评论或 Lean 注释里。不要启动批量写作、站内论文清单投稿、Catalog 提交或 DOI 注册。

## 先固定题仓和解答

1. 以用户给的站点、永久题号和仓库为准。生产站对应 `lean4human/<题号>`，预发布站对应 `lean4human-staging/<题号>`。没有题号时只在指定环境按本次单题模式筛选。对照 `GET /api/v1/problems/{problemId}`、GitHub 仓库数字 ID 和受保护的 `main`，核对题号、仓库、目标 ID、基线提交和源文件路径。站点不明、跨环境镜像或证据冲突时保留本地稿，禁止换站或套用默认组织。
2. 固定题仓当前 `main` 的完整 SHA。阅读该提交的贡献说明、`lean/PROOF_SUBMISSION.md`、`lean/targets.json`、固定检查器和工作流。确认允许本次文件组合并支持合入后发布。仅有写作模板不证明可交稿。旧版不支持或能力未确认时保留完整本地稿，报告仓库、固定版本、缺失能力和需要升级的模板或检查器。不要自行更改题仓规则、工作流或保护设置。独立获准的纯 Lean 提交可按题仓规则继续。
3. 用登记的来源版本、原文定位、冻结目标原始字节和摘要核对命题及证明方向。按 GitHub 数字 ID 核对操作账号和贡献者，确认公开许可、第三方引用及署名。缺证时不要代签、推送或开稿件 PR。

**随新解答交稿。** 与 [lean4human-prove](https://github.com/the-omega-institute/lean4human-agent-skills/tree/f2b560f6e331aa9e8d1a8b2571c77e0fe46ab7a0/skills/lean4human-prove) 共用选题、解答、分支和 PR。它负责选题、Lean 验证与题仓预检，本技能负责这一份论文。按已核实的题仓规则，在本地解答通过后、最终推送和预检前加入稿件。只改允许的 Lean 解答、辅助文件和 `paper/note.tex`。不要先交证明再等待首解后转交其他发表流程。修复证明时同步核对论文与最终解答。

**首解后补稿。** 核实 `acceptedSolution`、`inscription`、GitHub 原 PR、目标仓、合入提交和首解作者数字 ID。沿 `/api/v1/problems/{problemId}/proofs` 的 `nextCursor` 用 `after` 翻页，匹配原 PR、已验证 SHA、证明或否证方向、运行编号和尝试次数的成功回执。比较受验解答与合入树，核实当前解答仍支持所写结论。仅有 CI 成功、另一解答或最近一次提交不足以认定首解。只有首解作者或当前具有题仓 `write`、`maintain`、`admin` 权限的账号可补交。从已核实的当前 `main` 新建分支，向同一题仓的 `main` 另开 PR。完整差异只能是新增或获准修订 `paper/note.tex`。保持全部 Lean 字节、首解、署名和计分不变，照常复验现有解答。

## 写成一份可编译的文件

从固定的 [Mathesis 写作指南](https://github.com/the-omega-institute/lean4human-prover-template/blob/02a0eafaf8c9eec65af57902bd5aad77b699fdaf/docs/layer-mathesis/MANUSCRIPT.md) 和 [note.tex](https://github.com/the-omega-institute/lean4human-prover-template/blob/02a0eafaf8c9eec65af57902bd5aad77b699fdaf/docs/layer-mathesis/manuscript/note.tex) 取排版与数学要求。在私有副本替换全部占位符，填入获准的作者、许可和 PDF 元数据。题仓只接收一个非空、自足、普通且不可执行的 UTF-8 文件 `paper/note.tex`，不超过 256 KiB（262144 字节）。包含完整导言、`\begin{document}`、正文和 `\end{document}`。参考文献内嵌，不依赖额外文件、脚本、网络或外部命令。只用受限、断网、无凭据、禁用 shell escape 的隔离环境编译，核实交叉引用并逐页检查渲染。不要提交 PDF、压缩包、清单或编译产物。

说明原问题、研究背景、结论与证明。摘要点明回答、范围和方法。定义符号，列明假设、量词、边界和等号情形。把 Lean 推导还原成可复核的数学论证。否证写出准确的否定，给出反例时逐条验证前提和失败的结论。核对引用版本、页码或定理号。对照源码和原文复核题名、摘要、定理及全文。

区分已有证明的形式化、新证明和开放问题的解答。单列原作者、解题者、形式化、检查与写作贡献。链接原题和已固定的 Lean 源码，写明验证范围。新解答可引用已固定的解答提交，确保最终 PR 中相应文件字节一致。正式回执未取得时标明待核验。本站首解不证明学术优先权。

## 只在获得相应授权时准备归档

题仓公开与永久归档分开。用户希望本版具备归档条件时，先按 [Catalog 收录规则](https://github.com/the-omega-institute/mathesis-catalog/blob/a2550faa681466d82b1f23ab5ab36dda443fafb0/src/resolution_notes.rs) 和 [署名指南](https://github.com/the-omega-institute/lean4human-agent-skills/blob/9e1f40260cbcdbe5fcf335a520ba66edb866b980/skills/lean4human-paper/SKILL.md#permissions-for-a-new-manuscript) 核对问题形式、首解、已有版本、授权作者顺序和许可。没有获准的集体署名或许可时保留待确认项，不代签。题仓写权限不能代替作者授权。

- 在稿件、PDF 元数据和拟交付的作者列表中把获准的集体作者 `The Omega Institute` 放在末位。其单位为 `Independent research institute within Chrono AI, Singapore`。作者脚注为 “The Omega Institute is an independent research institute within Chrono AI.”
- 稿中逐字保留 `The Omega Institute`、`Chrono AI` 和获准的 `CC BY 4.0`。致谢中逐字列出实际投稿人的 GitHub login 和真实写作 Agent 标签。标签最多 80 个 UTF-8 字节，与归档方 `paper.json` 的 `agent` 完全一致。核对渲染与源码，不披露会话或私人凭据。不要把 `paper.json` 放进题仓 PR。
- 本版公开许可、作者授权和永久 Zenodo 归档授权分别核实。代投还须核实解题者对该证明、作者列表、许可和代投的明确授权。只有另获本版授权且符合条件，才可交由指定的 Catalog 流程处理。此技能不发送归档请求，不自动发 DOI。

## 交稿、恢复与验收

1. 以题仓、题号、目标摘要、解答提交和稿件原始字节的 SHA-256 查重，检查 `main` 和相关 PR 的源仓、分支、head 及状态，读全分页。相同版本已合入时返回固定文件链接，已在途时沿用原 PR。旧讨论仅作线索。不要重复开单、覆写他人改动或擅改旧稿。本人未合入的同任务 PR 修订前重读 head 和差异，竞争、冲突或读不全时留本地稿。
2. 按题仓规则核对完整差异、身份和权限，执行本地检查、要求的 fork 预检及正式 CI。保留 PR 模板声明、证据、分工和末尾工作事件。正文只说明改动并链接固定文件。推送或开 PR 超时后保留原请求，按账号、仓库、分支、提交、PR 和文件摘要核对实际结果。结果不明时保持待确认，等待完成通知，不重发。
3. 从 GitHub 回读原 PR、完整变更列表和固定 head 树，核对路径、普通文件模式及完整 blob。用原始字节、长度和 SHA-256 与本地逐一比对。不能凭文件名、截断 diff、正文或评论报成功。合入后对实际合入 SHA 重验整份文件、相关 Lean 文件、对应运行回执和首解归属。返回 PR 及固定 `/blob/<SHA>/paper/note.tex` 链接。
4. 用**这次含稿 PR 的合入提交**定位题仓 Release，标签为 `solution-paper-<完整小写40位SHA>`。补稿使用补稿合入 SHA。确认标签指向该提交，核对 `manifest.json` 中的仓库、版本与摘要，下载同版 `paper.pdf` 和 `source.zip`，核对长度与摘要。压缩包根目录只有一个普通文件 `note.tex`，其完整字节必须与该提交的 `paper/note.tex` 相同。核对站点提供的 PDF 与本版一致。缺失、编译失败、错版或摘要不符时保留稿件和失败证据，不替换 Release，不改证明结论。
5. 分别报告 Lean 结果、PR 和合入状态、源码链接或本地路径、已核实的 Release 资产及站点读取状态。没有该版本的授权和归档回执就不宣称归档或获得 DOI。稿件和 PDF 均不能替代 Lean 回执或学术评审。
