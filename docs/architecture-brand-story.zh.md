# 品牌叙事与发现者铭刻系统：需求与架构设计

[English](architecture-brand-story.md) · **简体中文**

本文档承接[全站品牌审计与战略方案](brand-audit-and-strategy.zh.md)，按照“需求分析 → 根因审计 → 数据与接口契约 → 前端信息架构 → 上游修复 → 验收与边界”的重型软件工程流程，完整设计 Lean4Human 品牌故事化与发现者永久铭刻展示方案。

---

## 1. 业务目标与范围

### 1.1 目标

1. **把故事讲起来**：访客进入站点 5 秒内即可看懂 Lean4Human 的核心定位——“数学发现是掘金；每道冻结命题是公开矿脉；Lean 内核是公正试金石；首个验证通过的发现者会被永久铭刻姓名”。
2. **让发现者姓名进入一级视野**：不再把首证贡献者埋在侧栏灰字或需要额外请求才能读到的证明历史中；在首页铭刻标本、首页已验证示例、题库列表行、命题详情首证铭牌、贡献指南与用户中心全链路贯通“首证铭刻”事实。
3. **提供真实数据支撑，不虚构任何指标**：首页账本遥测条与铭刻展示均直接读取数据库受信任回执，与 `PRD-problem-context.zh.md` 的文献诚实规范严格一致。
4. **修复上下游叙事断点**：同步修正上游题仓模板 `the-omega-institute/lean4human-prover-template` 的 `README.md`，使每一个新建题仓都清楚告知贡献者“首证合入即永久铭名并获得题仓维护权”，并链接回 Lean4Human 门户。

### 1.2 非目标与并行边界

- 不修改 Lean 内核验证判定、冻结 `Target.lean` 字节、发布审批流程或 GitHub App 自动合入安全规则。
- 不与正在推进的排行榜 PR（`#255` / Roadmap `#252`）冲突：我们的新页面使用独立路由 `/en/story` 与 `/zh/story`，接口使用 `/api/v1/problems/overview` 和现有列表/详情的向后兼容可选字段 `inscription`，与排行榜路由 `/leaderboard` 完全正交。
- 保留 PR `#251`（已合入 `dev`）的全部详情投票交互（`DetailVote`）与七类标签图标体系（`CategoryIcon` / `TagIcon`），并在视觉配色上与其语义色对齐。

---

## 2. 系统总体架构

```text
+------------------------------------------------------------------------------+
|  Browser SPA (React + TypeScript · Archival Obsidian & Engraved Gold Theme)  |
|                                                                              |
|  Header: [BrandMark Lean4Human] [Home] [Problems] [Story]  [Lang] [Account]  |
|                                                                              |
|  1. Home (/{locale}/)                                                        |
|     - Hero Masthead + Live Inscription Specimen (uses inscription)           |
|     - Live Ledger Telemetry Bar (GET /api/v1/problems/overview)              |
|     - 3-Step Gold-Mining Journey (Stake -> Lean Assay -> Permanent Name)     |
|     - Hot Frontier Veins (existing /problems/hot + Vote)                     |
|     - Inscribed Discoveries Gallery (proved/disproved + @discoverer plaque)  |
|                                                                              |
|  2. Story (/{locale}/story)                                                  |
|     - Manifesto + Metaphor & Honesty Boundary + Trust Chain Diagram          |
|     - Live Inscribed Discoveries Showcase + CTA to Open Veins                |
|                                                                              |
|  3. Catalog & Detail (/{locale}/problems, /{locale}/problems/{id})           |
|     - Catalog Row: Settled rows display compact "@author" inscription badge  |
|     - Detail Header: Prominent "Discovery Inscription Plaque" (if settled)   |
|       or "Unclaimed Vein" callout (if unproved) beside DetailVote            |
|     - Contribute Page: Clear first-verifier inscription & maintainer reward  |
|     - Account Page: Claim & view your permanently inscribed discoveries      |
+--------------------------------------+---------------------------------------+
                                       | Same-origin JSON (/api/v1/...)
                                       v
+------------------------------------------------------------------------------+
|  Rust Axum API (api/src/problems.rs, api/src/proofs.rs, catalog_policy.rs)   |
|                                                                              |
|  - with_proof_decision() (existing lookup on proofProblems.proofDecision)    |
|    NOW projects: _id (verifiedAt), verdict, proofSha, pullRequestNumber,     |
|                  runId, runAttempt, runUrl, author { githubId, login }       |
|  - GET /api/v1/problems          -> ProblemSummary (+ optional inscription)  |
|  - GET /api/v1/problems/{id}     -> ProblemDetail  (+ optional inscription)  |
|  - GET /api/v1/problems/overview -> CatalogOverview (live counts)            |
|  - Verus policy: api/src/catalog_policy.rs & browser_policy.rs               |
+--------------------------------------+---------------------------------------+
                                       | ReadConcern::majority()
                                       v
+------------------------------------------------------------------------------+
|  MongoDB (Existing collections — ZERO schema migration)                      |
|  - proofProblems (stage="ready", proofDecision -> ObjectId, repository.url)  |
|  - proofRecords  (_id -> UTC verifiedAt, verdict, proofSha, PR, run, author) |
+------------------------------------------------------------------------------+

+------------------------------------------------------------------------------+
|  Upstream: the-omega-institute/lean4human-prover-template (README.md)        |
|  - Explains first-verified-proof permanent attribution & maintainer rule     |
|  - Links back to Lean4Human portal & fixes brand casing                      |
+------------------------------------------------------------------------------+
```

---

## 3. 根因分析与后端数据契约

### 3.1 现有根因

在 `api/src/proofs.rs` 第 361–372 行，`with_proof_decision()` 已经通过 `$lookup` 精确查出了决定该命题终态的首条受信任回执（`_id == $proofDecision`），但投影阶段仅保留了 `{"_id": 0, "verdict": 1}`，丢弃了发现者 `author`、提交 `proofSha`、PR 编号、CI 运行信息和记录创建时间（`_id` 中的 ObjectId UTC 时间戳）。这导致：

- `ProblemSummary` 无法在首页和题库列表展示发现者姓名；
- `ProblemDetail` 虽返回按 `proofSha` 哈希降序排列的 `proofs`/`disproofs` 分页，但前端无法识别哪一条是敲定结论的首证决定记录，也拿不到验证日期；
- 首页无法获知全站实时矿脉与铭刻发现者统计。

### 3.2 新增与扩展接口契约（完全向后兼容）

#### A. `ProofInscription`（附加在 `ProblemSummary` 与 `ProblemDetail` 的可选字段 `inscription`）

当且仅当命题存在已核验的 `proofConclusion`（`status` 为 `proved` 或 `disproved`）且其 `repository.url` 合法时返回；待证命题省略该字段（`skip_serializing_if = "Option::is_none"`）。

```json
{
  "verdict": "proved",
  "proofSha": "3f975934000317cd81f73e8fe676a6216246f05b",
  "commitUrl": "https://github.com/lean4human/L4H-.../commit/3f975934...",
  "pullRequestNumber": "2",
  "pullRequestUrl": "https://github.com/lean4human/L4H-.../pull/2",
  "runId": "47706154038",
  "runAttempt": 1,
  "runUrl": "https://github.com/lean4human/L4H-.../actions/runs/47706154038/attempts/1",
  "author": {
    "githubId": "1593871",
    "login": "loning"
  },
  "verifiedAt": "2026-12-07T11:20:00Z"
}
```

- **时间来源**：直接从 `proofRecords._id`（MongoDB `ObjectId`）提取 UTC 秒级时间戳并格式化为 ISO-8601 `YYYY-MM-DDTHH:MM:SSZ`（无需新增字段，覆盖所有历史已验证记录）。
- **作者缺失降级**：若某条历史回执的 `author` 暂为空或格式无效，仍返回 `author: null` 的有效 `inscription`（保留 `commitUrl`、`pullRequestUrl`、`runUrl` 与 `verifiedAt`），前端展示已验证提交与运行链接，不编造作者名。
- **URL 安全构造**：复用现有 `problems::repository_url` 与 `ProofRecord::public` 的校验规则；对 `ProblemSummary` 的聚合投影增加 `repository.url` 字段以便构造可信链接。

#### B. `GET /api/v1/problems/overview`（公开账本概览）

- **OpenAPI operationId**：`getProofCatalogOverview`（不接受多余查询参数，未知参数返回 `400 invalid_catalog_query`）。
- **响应结构（`CatalogOverview`）**：

```json
{
  "totalProblems": 8,
  "unprovedProblems": 1,
  "provedProblems": 6,
  "disprovedProblems": 1,
  "inscribedDiscoverers": 1
}
```

- **统计口径**：
  - 仅统计 `problems::ready()` 的公开就绪命题；
  - `unprovedProblems + provedProblems + disprovedProblems == totalProblems`（在 `api/src/catalog_policy.rs` 用 Verus 证明守恒与分类一致性）；
  - `inscribedDiscoverers` 统计在已结题命题的首证决定回执（`proofConclusion`）中拥有有效十进制 `author.githubId` 的去重贡献者人数（改名不重复计数，无作者的回执不虚增人数）；
  - 查询设 `max_time(MAX_TIME)`（3 秒），单次聚合完成。

### 3.3 Verus 形式化策略扩展

- `api/src/catalog_policy.rs`：新增纯策略函数（如 `inscription_visible(has_decision: bool, valid_repository: bool) -> bool` 与 `overview_totals_consistent(...)`），纳入现有 `verify.catalog-policy` Verus 证明根。
- `.chrono-harness/verification/browser_policy.rs` & `web/src/browserPolicy.ts`：新增前端展示判定纯函数 `inscription_display(settled: bool, has_inscription: bool, has_author: bool)`（`Hidden | CommitOnly | Named`），确保未结题不显示铭牌、无作者时不伪造姓名，受 `verify.browser-policy` 穷举校验。

---

## 4. 前端信息架构与模块拆分

| 模块 / 文件 | 职责 | 负责实现方式 |
| --- | --- | --- |
| `web/index.html`、`web/public/favicon.svg` | 修复 `theme-color` 为 `#0b0c0f`，补全中英品牌描述/OpenGraph 与定制 SVG favicon | `claude -p --model opus` |
| `web/src/theme.css`、`web/src/styles.css`、`web/src/navigation.css` | 落地 Archival Obsidian & Engraved Gold 品牌色板层、字阶体系、页头页脚品牌细节 | `claude -p --model opus` |
| `web/src/BrandMark.tsx` | 定制几何铭印 SVG 组件，替代通用 `LibraryBig` 图标 | `claude -p --model opus` |
| `web/src/DiscoveryInscription.tsx` + `web/src/inscription.css` | 统一的“发现铭牌”组件体系：Hero 标本卡（`HeroInscriptionPlate`）、列表行紧凑铭章（`InlineInscriptionBadge`）、详情页首证铭牌（`DetailInscriptionPlaque`）与待证矿脉呼召卡（`UnclaimedVeinBanner`） | `claude -p --model opus` |
| `web/src/HomePage.tsx` + `web/src/home.css` | 三幕式首页：Hero（核心叙事 + 双 CTA + 实时铭刻标本）→ 账本实时遥测条 → 掘金三步流程 → 热门待证矿脉与铭刻发现画廊 | `claude -p --model opus` |
| `web/src/StoryPage.tsx` + `web/src/story.css` | 独立双语品牌故事页（`/{locale}/story`）：完整宣言、掘金隐喻与诚实边界、可信验证链可视化图解、实时已铭刻发现墙、直达题库 CTA | `claude -p --model opus` |
| `web/src/ProblemsPage.tsx` + `web/src/problems.css`、`web/src/AccountPage.tsx`、`web/src/AccountContributions.tsx` | 接入列表铭章、详情首证铭牌、贡献页首证规则突出提示与用户中心“认领铭刻发现”叙事 | `claude -p --model opus` |
| `web/src/problems.ts`、`web/src/locale.ts`、`web/src/main.tsx`、`web/src/portalTools.ts`、`web/src/messages.ts` | 新增 `ProofInscription` / `CatalogOverview` 类型与运行时校验、`story` 路由与 Assistant 页面工具、`readCatalogOverview` API 客户端 | `codex-cli` |
| `web/src/messages/{en,zh}/{home,problems,shell,account,story}.json` | 双语完整品牌文案（严格执行三问检验、零 AI 套话、诚实文献分层） | `claude -p --model opus` + `codex-cli` 测试核验 |
| `web/src/*.test.ts`、`.chrono-harness/FILEMAP.json`、`spec/catalog.json` | 补齐单元测试（路由、API 校验、铭牌策略、Assistant 工具）、全量 FILEMAP 登记与产品规格更新 | `codex-cli` |

---

## 5. 上游修复方案（`the-omega-institute/lean4human-prover-template`）

经核查，生产环境中每个由门户新建的题仓均直接拼接上游模板的 `README.md`。当前模板 `README.md` 存在三处事实缺口：

1. 标题写作小写 `# lean4human Proof Workspace`（品牌名大小写不一致）。
2. 全文未提及 Lean4Human 现已生效的生产规则（`#133`）：首个合入受保护 `main` 的有效证明或否证确定首证作者，永久铭刻其 GitHub 身份并授予该题仓后续维护权，其他作者指向 `main` 的 PR 将被自动关闭。
3. 缺少指向 Lean4Human 公开门户及中英文题库的链接。

**修复路径**：按 `collaboration.github-contribution`，鉴于当前账号对 `the-omega-institute/lean4human-prover-template` 具备维护与提交权限，直接在上游仓库新建 Issue、创建修复分支更新双语 `README.md`、运行上游仓库检查并提交 PR 合入 `main`。

---

## 6. 路线图拆解与验收矩阵

| 子事项 | 范围 | 核心验收标准 |
| --- | --- | --- |
| **子事项 1（战略与文档）** | 品牌审计、战略、故事、架构设计与仓库 README 更新 | 四份中英文设计文档落库并在 `FILEMAP.json` 登记；仓库 README 与生产现状一致。 |
| **子事项 2（上游模板修复）** | `the-omega-institute/lean4human-prover-template` | 上游 Issue + PR 合入，双语 `README.md` 明确说明首证铭刻与维护权规则并链接门户，上游 CI 全绿。 |
| **子事项 3（后端铭刻与概览 API）** | `api/src/proofs.rs`、`problems.rs`、`catalog_policy.rs`、`tests/` | 列表与详情对已结题命题返回可信 `inscription`（含 `author`、`verifiedAt`、`proofSha`、链接）；`GET /api/v1/problems/overview` 返回准确实时计数；Rust 单测、MongoDB 集成测试与 Verus 证明全部通过。 |
| **子事项 4（品牌视觉、首页、故事页与全站铭刻体验）** | `web/` 视觉系统、品牌徽章、首页、`/story`、题库/详情铭牌、贡献与用户中心 | 宽窄屏与中英文页面完整讲清“数学发现是掘金，铭刻发现者名字”；所有已结题命题展示首证发现者铭牌；无 `theme-color` 错配；前端单测、构建、`verify.browser-policy` 与真实无头浏览器检查全部通过。 |
| **子事项 5（集成落地与生产验收）** | PR 合入 `dev`、全量 `chrono-harness check`、线上部署核验 | PR 必需检查全绿并合入 `dev`；生产或构建产物实测通过；所有子 Issue 与总路线图 Issue 逐项勾选并自动关闭。 |
