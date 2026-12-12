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
|     - Catalog ledger bar (GET /api/v1/problems/overview, 10m materialized view)|
|     - 3-Step Gold-Mining Journey (Stake -> Lean Assay -> Permanent Name)     |
|     - Hot Frontier Veins (/api/v1/problems/hot Actor + Vote)                 |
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
|  - with_accepted_solution() (proofProblems.acceptedSolution)                 |
|    projects: _id (verifiedAt), verdict, proofSha, pullRequestNumber,         |
|                  runId, runAttempt, runUrl, author { githubId, login }       |
|  - GET /api/v1/problems          -> ProblemSummary (+ optional inscription)  |
|  - GET /api/v1/problems/{id}     -> ProblemDetail  (+ optional inscription)  |
|  - GET /api/v1/problems/overview -> catalogSnapshots / overview / published  |
|  - GET /api/v1/problems/tags|subjects -> CatalogTaxonomyBoard (Kameo Actor)  |
|  - GET /api/v1/problems/hot      -> HotProblemsBoard (Kameo Actor + Vote)    |
|  - Verus policy: api/src/catalog_policy.rs & browser_policy.rs               |
+--------------------------------------+---------------------------------------+
                                       | ReadConcern::majority()
                                       v
+------------------------------------------------------------------------------+
|  MongoDB                                                                     |
|  - proofProblems (stage="ready", proofDecision, acceptedSolution, repository) |
|  - proofRecords  (_id -> UTC verifiedAt, verdict, proofSha, PR, run, author) |
|  - catalogSnapshots (_id="overview", published counts and read time)         |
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

`proofDecision` 从核验回执确定目录状态。已登记的 `acceptedSolution` 关联首个实际合入受保护 `main` 的有效证明或否证。公开铭刻从这份合入回执读取署名、提交、PR、CI 运行和验证时间，详情页可以在证明历史中标明同一份首解。

### 3.2 新增与扩展接口契约（完全向后兼容）

#### A. `ProofInscription`（附加在 `ProblemSummary` 与 `ProblemDetail` 的可选字段 `inscription`）

已结题命题具备合法题仓地址及可核验的 `acceptedSolution` 回执时返回该字段。合入证据或作者身份待确认时省略铭刻，详情仍可展示已经核验的证明历史。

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
- **URL 安全构造**：复用现有 `problems::repository_url` 与 `ProofRecord::public` 的校验规则；对 `ProblemSummary` 的聚合投影增加 `repository.url` 字段以便构造可信链接。

#### B. `GET /api/v1/problems/overview`（公开账本物化视图）

- **OpenAPI operationId**：`getProofCatalogOverview`（不接受多余查询参数，未知参数返回 `400 invalid_catalog_query`）。
- **响应结构（`CatalogOverview`）**：

```json
{
  "updatedAt": "2026-12-07T16:00:00.000Z",
  "totalProblems": 16,
  "unprovedProblems": 7,
  "provedProblems": 6,
  "disprovedProblems": 3,
  "inscribedDiscoverers": 2
}
```

- **统计口径与发布**
  - 所有 API 副本按同一主键读取 MongoDB 中已发布的账本。刷新失败时仍显示上一次成功发布的统计和原始时间。首次发布前或点读失败时返回 HTTP 503。[账本发布与恢复](architecture.zh.md#发布命题账本)
  - 仅统计 `problems::ready()` 的公开就绪命题；
  - `unprovedProblems + provedProblems + disprovedProblems == totalProblems`（在 `api/src/catalog_policy.rs` 用 Verus 证明守恒与分类一致性）；
  - `proofDecision` 决定命题状态。对于能显示首解铭刻的命题，`inscribedDiscoverers` 按已接纳首解的 `author.githubId` 去重，并在前端账本条中以独立鎏金发现者格链向 `/{locale}/leaderboard`；
  - 后台刷新查询设 `max_time(MAX_TIME)`（3 秒）与外层超时保护。

### 3.3 Verus 形式化策略扩展

- `api/src/catalog_policy.rs` 验证铭刻展示的结题、合入及题仓条件，并验证概览总数守恒。两项策略都使用 `verify.catalog-policy`。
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

---

## 7. 第二阶段架构演进：全链路四幕故事与社区荣耀体系（路线图 #519）

随整篇论文清点（`lean4human/paper-inventories`）与公开双分类排行榜（`lean4human/proof-contributor-leaderboard`）先后上线生产，门户在既有架构上平滑扩展为“**四幕全链路故事 + 多角色社区荣耀**”，零新真源集合、零新 Verus 二进制：

```text
+---------------------------------------------------------------------------------+
|  Browser SPA (/{locale}/ · /story · /papers · /leaderboard · /contributors/:id) |
|                                                                                 |
|  1. Story & Home & Papers: 4-Act Narrative + Real Non-Linear Branches           |
|     (Chart Papers -> Blind Review -> Kernel Assay -> Inscribe Names)            |
|     Live dual ledger: GET /api/v1/problems/overview + anonymous /api/v1/papers  |
|                                                                                 |
|  2. Honors Hall (/{locale}/leaderboard):                                        |
|     - Recent Verified First-Solution Spotlight (recentHighlights, top 3)        |
|     - Honest Totals Strip (totals: discoverers, classified + uncategorized)     |
|     - Dual Classified Tables + All Inscribed Discoverers (uncategorized incl.)  |
|     - Live Anonymous Public Papers Showcase (credentials: 'omit', no 10m cache) |
|                                                                                 |
|  3. Public Contributor Profile (/{locale}/contributors/{githubId}):             |
|     - Permanent GitHub Honors Profile (GET /api/v1/contributors/{githubId})     |
|     - Category/Verdict breakdown + paginated accepted first-solution plaques    |
|     - Strictly public proof data only (zero NyxID / paper / binding leakage)    |
|                                                                                 |
|  4. Private Personal Honors Hub (/{locale}/account + /account/agent-activity):  |
|     - BrowserSession-only GET /api/v1/account/honors (Cache-Control: no-store)  |
|     - 8 derived verifiable milestones with 3-way Verus-verified visibility      |
|     - Proof summary + Paper summary, credits, pendingLimit, standing & appeals  |
+---------------------------------------+-----------------------------------------+
                                        | Same-origin JSON (/api/v1/...)
                                        v
+---------------------------------------------------------------------------------+
|  Rust Axum API (api/src/leaderboard.rs, contributors.rs, honors.rs, proofs.rs)  |
|  - GET /api/v1/leaderboard (+ WS /live): optional representative title/date,    |
|    entries[].representative, recentHighlights ($topN + $facet), totals          |
|  - GET /api/v1/contributors/{githubId}: proofRecords-first index -> lookup      |
|    proofProblems (ready + valid acceptedSolution), majority read, max_time(3s)  |
|  - GET /api/v1/account/honors: BrowserSession-only, double-checked GitHub bind  |
|    (409 on change), papers::community::round_credits + governance standing      |
|  - GET /api/v1/account/contributions: optional verdict & category               |
|  - Verus: catalog_policy.rs, publication_policy.rs, verification/browser_policy |
+---------------------------------------------------------------------------------+
```

### 7.1 关键工程与隐私边界（经 3 席位独立架构评审锁定）

1. **路由与助手隔离（`web/src/locale.ts`、`portalTools.ts`、`main.tsx`）**：保持 `portalPages` 与 `type Page` 集合不变（不破坏现有导航与助手工具契约）；导出 `RoutePage = Page | 'contributor'`、`validGitHubId`、`contributorHref`、`parseContributorId`，仅允许确认的首解作者生成指向 `/{locale}/contributors/{githubId}` 的可点击链接（`browserPolicy::contributor_link_allowed`），证明历史中的非首解作者绝不生成 404 链接。
2. **OpenAPI 与身份边界（`api/src/catalog.rs`）**：公开档案 `getPublicContributorProfile` 同时发布到 `/api/openapi.json` 与 `/api/nyxid/openapi.json`；私有总览 `readMyAccountHonors` 限定为 `BrowserSession`-only，仅收录于 `/api/openapi.json`、自动排除出 `/api/nyxid/openapi.json`。
3. **上游同步修复**：在 `the-omega-institute/lean4human-prover-template` 修复 `README.md` 残留退役域名 `lean4human-lean4human.apps.nyxid.ai`，切换至 `https://lean4human.org` 并补齐故事页、荣耀榜与账号页入口（已通过[上游 #104](https://github.com/the-omega-institute/lean4human-prover-template/issues/104) 与 [PR #105](https://github.com/the-omega-institute/lean4human-prover-template/pull/105) 合入 `main` `e03076b6` 并关闭）。
4. **路线图追踪**：[总路线图 #519](https://github.com/the-omega-institute/lean4human/issues/519) · [文档与规格 #520](https://github.com/the-omega-institute/lean4human/issues/520) · [后端荣耀与 Verus #521](https://github.com/the-omega-institute/lean4human/issues/521) · [四幕故事前端 #522](https://github.com/the-omega-institute/lean4human/issues/522) · [荣耀殿堂与个人中心 #523](https://github.com/the-omega-institute/lean4human/issues/523) · [集成验证与生产验收 #524](https://github.com/the-omega-institute/lean4human/issues/524)。

---

## 8. 第三阶段架构设计：知识图谱双维投影、交互式局部星图与全链路可追根荣耀（2026-12-12）

本节承接[《品牌战略 §08：发现与绘制人类知识图谱》](brand-audit-and-strategy.zh.md#08--第三阶段叙事升级发现与绘制人类知识图谱2026-12-12-完整方案讨论稿)与[《全站荣耀体系整体升级总案》](PRD-community-honors.zh.md)，遵循 `app-frameworks` 技能流程，在**零新增真源表、零图数据库依赖、零新增 Verus 二进制、完全向后兼容**的前提下，定义后端聚合投影、Verus 业务契约、交互式知识星图可视化与跨仓协同规范。

### 8.1 `chrono-kameo-es`（`v0.5.1` · `3aff548`）完整示例对照与存储选型

核对宿主 `api/Cargo.lock` 锁定的 `chrono-kameo-es` `v0.5.1`（提交 `3aff54898c949289df2624ac531b21a242eb3276`）六个示例与本站 Redis + MongoDB 拓扑，逐项确定本阶段各读写的权威源与一致性保证：

| 上游 DEMO 入口 | 解决的核心问题 | 在本阶段功能中的适用性与取舍结论 |
| --- | --- | --- |
| `order`（默认 / `ship` / `project` / `reconcile`） | 持久事件流与可补建查询投影的边界 | **复用既有机制，不新增写流。** 题目首解投影 `honorsAcceptedSolutions` 已采用 `MongoProjection` 版本化幂等写入与 UTC 窗口 `reconcile_window` 对账；论文胜出决定已由 `papers/decision.rs` 事件流保证单决定位唯一胜出 |
| `order_cluster`（三节点成员与故障恢复） | 多 API 副本并发写入与节点退出后的版本一致性 | **适用。** 本站生产运行 3 个 API 副本，所有新增图谱与荣耀字段均从 MongoDB 权威集合读取，不依赖单副本本地内存私有状态 |
| `leaderboard`（幂等计分与赛季排名重建） | 同结果重投不重复加分、投影中断可从源重建 | **部分适用（仅限命题首解侧）。** 命题首解双榜继续使用 `honorsAcceptedSolutions` + 10 分钟 `ContributorBoard` Kameo Actor；**论文作品与轮次严禁放入 10 分钟榜单快照**，因为论文治理退回或作者撤回要求公开出口 0 秒延迟即时消失 |
| `tournament`（同页多操作差异化保证） | 同一页面混合强一致条件写、投影排名与可容忍延迟的统计 | **直接采用其分层思想。** 荣耀殿堂同页并列两柱：「节点首证铭刻」读 10 分钟 Kameo 快照（高吞吐、允许窗口内延迟）；「文献测绘成果」由浏览器以 `credentials: 'omit'` 直读 MongoDB `ReadConcern::majority()` 实时聚合 |
| `realtime`（Redis Pub/Sub 在线通知与租期心跳） | 至多一次在线广播与跨副本会话去重 | **复用既有 `/api/v1/leaderboard/live` 与 `/api/v1/problems/overview/live`。** 知识图谱单篇作品拓扑为低频点读，直接走带 `max_time` 保护的 HTTP GET，无需新增 WebSocket 频道 |
| `bench`（首次写、重复写与 Top-N 读吞吐压测） | 同输入规模下对比 P95 延迟与载荷字节 | **适用作上线门禁。** `planResults` 已内嵌在 `papers` 文档内，在既有聚合管道内用 `$filter` / `$size` 计算四类边计数，零额外跨集合 `$lookup`；合入前实测对比扩展前后延迟与响应字节 |

### 8.2 调用链、权威源、隔离键与故障恢复矩阵

```text
+---------------------------------------------------------------------------------------------------+
| 浏览器端 (React 19 + TypeScript · Archival Obsidian & Engraved Gold · 零重型 3D/图谱第三方依赖)    |
|                                                                                                   |
|  [首页 / 故事页]                     [荣耀殿堂 /leaderboard]            [作品页 & 题页双向图谱]    |
|   - 知识图谱四幕叙事 + 五条诚实红线   - 双柱切换/并列：                  - WorkKnowledgeGraph.tsx  |
|   - 60 格节点刻度 + 文献织网实证卡      A. 节点首证铭刻 (双榜+总账本)      (交互式星盘有向子图)    |
|                                         B. 文献测绘成果 (四类边+纠错致谢) - 题页上游文献坐标回链   |
|  [黑金测绘碑刻卡 trophyCard.ts]      [个人荣耀中心 /account]             - 验证史首解/后续解答铭章 |
|   - kind: 'paper_work' 1200x630 PNG   - 8 项里程碑一键直达原始回执                                 |
|   - 学术引用 + GitHub README 片段     - 永久科研荣誉 vs 当前参与资格分区                           |
+------------------+----------------------------------+-------------------------------+-------------+
                   | 匿名公开直读 (credentials: omit)  | 快照 + WS                     | BrowserSession (no-store)
                   v                                  v                               v
+------------------+----------------------------------+-------------------------------+-------------+
| Rust Axum API                                                                                     |
|  1. GET /api/v1/papers & /api/v1/paper-works[/{id}] (papers.rs, papers/works.rs)                  |
|     - 权威源: MongoDB `papers` + `proofProblems` (ReadConcern::majority, max_time 15s)            |
|     - 增量输出: edgeCounts {create,local,external,derived}, readyProblems, contributor,           |
|       addressedCommentCount, 以及作品详情的 bounded `topology` (最新公开已核定轮次的有向边集)      |
|  2. GET /api/v1/problems/{problemId} (problems.rs)                                                |
|     - 权威源: MongoDB `proofProblems` + `proofRecords` (max_time 3s)                              |
|     - 增量输出: chartedWorks[] (由本行 workSources + references 原地派生，零额外查询)              |
|  3. GET /api/v1/account/honors (honors.rs, papers/activity.rs)                                    |
|     - 权威源: `honorsAcceptedSolutions`/`proofRecords` + `papers` + `paperCases`                  |
|     - 隔离键: VerifiedBrowserSession + 读前读后双重 GitHub 绑定核对 (变动返 409)                   |
|     - 增量输出: milestones[].evidence (HonorEvidenceRef), papers.latestEvidence, papers.chartedEdges|
+---------------------------------------------------------------------------------------------------+
```

- **权限与隐私隔离**：
  - 公开接口仅匹配 `corrections::public_filter(&["changes-requested"])` 与 `problems::ready()`；一旦轮次转为 `returned`、`withdrawn` 或受治理限制，下次匿名请求立即排除该轮及其边计数。
  - `GET /api/v1/account/honors` 严格保持 `BrowserSession`-only 与 `Cache-Control: no-store`，不进入 `/api/nyxid/openapi.json`。当某轮论文对调用者无 `has_activity_context`（如非作者在受限轮次上的历史账目）时，Verus 策略强制省略 `title` 与 `locator`，绝不泄漏受限论文标题。
- **断线、重启与空态恢复**：
  - 所有新增字段均为只读实时派生或随既有文档原地投影，API 进程任意时刻重启零状态丢失、无需数据迁移脚本。
  - 历史缺时间戳返回 `at: null`；早期轮次无 `decisionSlot` 公开代号时省略 `contributor` 而完整保留四类知识边计数；荣耀殿堂任一侧接口失败时另一侧独立正常交互。

### 8.3 向后兼容的增量 JSON 接口契约

所有扩展字段均为可选字段（`skip_serializing_if` 或前端 Zod `.optional()`），旧客户端与滚升期间的新旧副本完全兼容：

1. **四类有向知识边统计 `PaperEdgeCounts`**（附加于 `GET /api/v1/papers` 的 `papers[]`、`GET /api/v1/paper-works` 的 `works[]` 及 `GET /api/v1/paper-works/{id}` 的 `work`）：
   - `edgeCounts?: { create: u64, local: u64, external: u64, derived: u64 }`：仅统计轮次已生成的 `planResults` 中四类已核定处置条目数（未进入执行的待审草稿不虚报已确认边，或显式区分计划与已执行回执）。
   - `contributor?: String`：仅在存在 `decisionSlot` 时返回 `SHA-256("paper-public-contributor/" + owner)`。
   - `addressedCommentCount?: u64`：本版（或该作品最新公开采纳版）通过 `addressedComments` 显式采纳的父版公开纠错条数。
2. **单篇作品局部知识拓扑 `WorkTopology`**（附加于 `GET /api/v1/paper-works/{id}` 顶层可选字段 `topology`）：
   - 选取该作品当前最新一轮具备 `planResults` 的公开轮次（上限 200 条目），返回 `{ roundId, status, contributor?, supersedes?, addressedCommentCount, edges: WorkTopologyEdge[] }`。
   - 每条 `WorkTopologyEdge` 含：`{ locator, form, kind: "create" | "local" | "external" | "derived", target?, problemId?, problemStatus?: "unproved" | "proved" | "disproved" | "unknown", publicationStage? }`。其中 `problemId` 与 `problemStatus` 仅在关联目标满足 `problems::ready()` 时填充；尚未准入完成的新建条目保留 `publicationStage`（前端显示「准入核验中」）。
3. **命题详情上游文献坐标 `ChartedWorkRef`**（附加于 `GET /api/v1/problems/{problemId}` 可选字段 `chartedWorks`）：
   - 从当前命题文档已有的 `workSources` 与 `references` 原地构造：`{ workId, title, locator?, sourceUrl?, confirmed }`，其中 `workId` 与 `papers/works.rs` 的规范键严格一致（`confirmed ? id : id + "." + problemId`），确保点击必能打开对应作品详情而不产生 404。
4. **私有荣耀一键追根指针 `HonorEvidenceRef`**（附加于 `GET /api/v1/account/honors`）：
   - `milestones[].evidence?: { targetKind: "problem" | "paper_round" | "paper_activity", targetId: String, title?: String, pullRequestNumber?: String, proofSha?: String, verdict?: "proved" | "disproved", locator?: String }`。
   - `papers.latestEvidence?: { targetKind: "paper_round" | "paper_activity", roundId: String, role: "curator" | "corrector" | "reviewer" | "objector", title?: String, locator?: String, at?: String }`。
   - `papers.chartedEdges?: { create: u64, local: u64, external: u64, derived: u64 }`（汇总本人获采纳清单为知识图谱贡献的四类有向边总数）。

### 8.4 Verus 形式化契约设计（复用既有证明根，零新增 Verus 二进制）

| 所在证明根与验证操作 | 新增/扩展生产判断函数 | 形式化后置条件（`ensures`）保证的业务不变量 |
| --- | --- | --- |
| `api/src/publication_policy.rs`<br>`verify.publication` | `edge_counts_summary(create: u64, local: u64, external: u64, derived: u64)` | 四类已核定有向边无溢出求和守恒；当 `create == 0 && (local > 0 \|\| external > 0 \|\| derived > 0)` 时判定为有效的「零新题纯织网测绘成果」（`ZeroNewProblemCharted`），防止前端或聚合将其丢弃为空作品 |
| `api/src/catalog_policy.rs`<br>`verify.catalog-policy` | `milestone_evidence_policy(kind: MilestoneKind, has_context: bool, round_public: bool)` | ① `PrivateOnly` 里程碑（独立核验、成立异议）恒定向到私有 `paper_activity` 视图且永不允许生成公开分享主题；② 当 `!has_context`（受限且非可读上下文）时，强制 `include_title == false`，静态杜绝受限论文标题泄漏 |
| `.chrono-harness/verification/browser_policy.rs` & `web/src/browserPolicy.ts`<br>`verify.browser-policy` | `work_share_allowed(public_work: bool, has_edges_or_problems: bool, includes_private_review: bool)` 与 `solution_history_role(has_accepted_sha: bool, matches_accepted_sha: bool)` | ① 仅在作品公开、至少含一条已核定知识边或公开节点、且 `includes_private_review == false` 时开放「知识图谱测绘黑金卡」导出；② 题页验证历史仅在已确认首解 SHA 且严格相等时标为 `first_accepted`，其余已验证提交标为 `verified_followup`，未确认首解时标为 `verified_unsettled` |

### 8.5 交互式「局部知识星图」与黑金测绘碑刻卡设计（`web/src/`）

1. **交互式局部知识星图（`web/src/WorkKnowledgeGraph.tsx` + `workKnowledgeGraph.css`）**：
   - **零外部图谱库依赖**：使用纯 TypeScript 确定性极坐标/分层星盘布局算法 + 高清响应式 SVG（配暗金辉光滤镜与 CSS 硬件加速过渡），延续 `MathObservatory3D` 的**档案黑曜石与铭刻鎏金（Archival Obsidian & Engraved Gold）**美学。
   - **视觉拓扑层次**：
     - **中心星盘核（Work Core）**：当前测绘文献作品，外环刻有四类知识边的等比鎏金/翡翠/星蓝弧段刻度；
     - **内环主条目与推导有向弧（`derived` Curved Directed Arcs）**：当条目 B 由同篇主条目 A 推出时，绘制带方向箭头的金色贝塞尔测地弧 `A ⟹ B`，悬停或键盘聚焦任一节点时高亮整条推导链并淡化无关边；
     - **外环三类跨界锚点**：**新辟命题节点（`create`）**按实时真值着色（翡翠绿=已证明、星蓝/朱砂=已否证、呼吸暗金=待探索未知节点、虚线环=准入核验中）；**连通站内节点（`local`）**以双环同心坐标标识跨文献共引；**外部大陆锚点（`external`）**以八角星芒锚标指向 Mathlib 等外部形式化定理库。
   - **无障碍、性能与克制防乱门禁**：
     - 拒绝杂乱无章的随机力导向模拟：布局对同一输入 100% 确定性输出，节点过多（>24 项）时自动按四类边象限聚类展开，保持字迹锐利可读；
     - 每个 SVG 节点均具备语义化 `<button>` / `<a>` 键盘焦点、`aria-label` 及下方同步联动的「四类知识边筛选明细表」；点击节点直接跳往对应 `L4H-` 题页、外部定理链接或页内定位锚点；
     - 严格遵守 `prefers-reduced-motion: reduce`（关闭流光脉冲动画，呈现静态精密铜仪刻线）。
2. **黑金「知识图谱测绘碑刻卡」（`trophyCard.ts` `PaperWorkTrophySubject` + `ShareHonorBar.tsx`）**：
   - 纯前端 Canvas 2D 渲染 1200×630 PNG：顶部镌刻八角 `BrandMark` 印章与 `LEAN4HUMAN · VERIFIED KNOWLEDGE GRAPH`，中部呈现文献标题、出处状态（未核实必标「出处待确认」）、右侧微缩金色星盘环与四类已核定知识边统计格（外部定理锚定 · 主从推导边 · 站内节点连通 · 新辟/已点亮节点），底部标注论文域公开代号短章（若有）与作品固定 URL，配套一键复制学术引用、GitHub README 片段与自愿分享到 X。

### 8.6 路线图子事项拆分与并行协作分工

| 序号 | 子事项职责范围 | 执行引擎（遵循 Guardrail） | 前置依赖与并行方式 |
| --- | --- | --- | --- |
| **子事项 1** | 需求分析、知识图谱品牌叙事蓝本、系统架构设计文档与 `spec/catalog.{zh.md,json}` 规格同步 | Gemini（纯散文设计文档）+ `codex-cli`（JSON 规格与 Git 提交） | 起点阶段，锁定前后端 JSON 契约 |
| **子事项 2** | 上游 `lean4human-prover-template`（双语 `README.md` 知识图谱节点说明、论文目录与荣耀中心入口）及 `lean4human-agent-skills`（`/api/v1/paper-works` 发现指引）修复与合入 | `codex-cli` | **与子事项 3、4 完全并行**（独立上游仓库 Issue + PR + CI 合入） |
| **子事项 3** | 后端 `works.rs` / `papers.rs` 四类边与局部拓扑投影、`problems.rs` 上游文献回链、`honors.rs` / `activity.rs` 可追根证据指针、Verus 证明扩展及 Rust 集成/压测/恢复测试 | `codex-cli` | 依赖子事项 1 契约；**与子事项 2、4 并行**（严格限定 `api/` 目录） |
| **子事项 4** | 全站知识图谱四幕双语文案、`WorkKnowledgeGraph.tsx` 交互式局部知识星图、双柱荣耀殿堂、题页双向回链与验证史角色铭章、`PaperWorkTrophySubject` 黑金测绘卡、可点击 8 里程碑个人中心 | `claude -p --model opus`（UI/交互可视化/双语文案）+ `codex-cli`（`browser_policy` 与 Vitest 测试） | 依赖子事项 1 契约；**与子事项 2、3 并行**（严格限定 `web/` 目录） |
| **子事项 5** | `FILEMAP.json` 核对、全量 `mise exec -- chrono-harness check`、本地延迟与故障恢复实测、向 `dev` 提 PR 并通过 CI、Staging 公网部署验收及全部子/父 Issue 自动闭环关闭 | `codex-cli` + 独立只读审查 | 汇聚子事项 2、3、4 成果后完成最终集成交付 |

**跟踪** [路线图 #1000](https://github.com/the-omega-institute/lean4human/issues/1000) · [#1001](https://github.com/the-omega-institute/lean4human/issues/1001) · [#1002](https://github.com/the-omega-institute/lean4human/issues/1002) · [#1003](https://github.com/the-omega-institute/lean4human/issues/1003) · [#1004](https://github.com/the-omega-institute/lean4human/issues/1004) · [#1005](https://github.com/the-omega-institute/lean4human/issues/1005)

---

## 9. 第四期系统架构设计：全逻辑形式化知识图谱、多领域分类保底与规约入图

本节与[《品牌战略 §09：不止于数学定理——一切可形式化逻辑皆可入图定真》](brand-audit-and-strategy.zh.md#09--第四阶段叙事升级不止于数学定理一切可形式化逻辑皆可入图定真2026-12-12)配对，严格按照 `.agents/skills/app-frameworks/SKILL.md` 完成 `chrono-kameo-es` `v0.5.1`（`3aff548`）全量示例核对、读写所有权与恢复边界分析、Verus 证明扩展及前端懒加载交互架构设计。

### 9.1 `chrono-kameo-es` `v0.5.1` (`3aff548`) 全量 DEMO 清点与存储一致性选型

宿主 `api/Cargo.lock` 锁定 `chrono-kameo-es` `v0.5.1`（上游提交 `3aff54898c949289df2624ac531b21a242eb3276`）。针对本次升级涉及的「多领域分类快照」「跨领域作品/RFC 入图聚合」与「冻结原稿兼容边界」，逐项对照六个示例及参考提交 `354ff75` 的七种存储组合：

| 上游示例入口（`3aff548`） | 上游验证的机制与故障断言 | 第四期业务操作适用性与差异说明 |
| --- | --- | --- |
| `order`（默认 / `ship` / `project` / `reconcile`） | 持久化优先事件追加 vs 版本化投影对账补建 | **采用投影幂等补建思想，不新增写事件流。** `work_sources::reconcile` 在首次准备时对缺少 `workSources` 或 `workSourcesRule != 2` 的 `proofProblems` 行按已观测 `revision`（或原始 `references` + `tags` 值相等守卫）分批（`<= 128` 条、`<= 8 MiB`、`w: majority, j: true`）补建派生作品键；并发编辑命中版本守卫时至多重试一次，零覆盖并发新版本 |
| `order_cluster`（三节点成员与故障恢复） | 多节点并发命令唯一接受与宿主退出后幸存节点一致读取 | **适用。** Staging 与生产均运行 3 个 API 副本 + 2 个 Web 副本；`workSources` 存于共享 MongoDB，`CatalogTaxonomyBoard` 在各副本由同一 MongoDB 聚合与确定性预置种子构建，单副本退出不影响其余副本返回一致分类与作品视图 |
| `leaderboard`（幂等计分与赛季排名重建） | 同结果 ID 重投不重复计分、投影可从权威源重建 | **保持零改动。** 首解双榜仍严格依据 5 类主 `SourceForm`（`proved-in-source` vs `conjecture`/`open-question` vs `definition`/`other`）经 `honorsAcceptedSolutions` `MongoProjection` 计分；新增的形式化性质标签（如 `safety-invariant`、`cryptographic-reduction`）作为附加 `form` 描述标签共存，不改变任何既有首解归类或积分 |
| `tournament`（同页多操作差异化保证） | 同一页面混合强一致条件写、窗口快照与实时查询 | **直接适用。** 题库筛选栏读 `CatalogTaxonomyBoard` 内存快照（0 次每请求数据库 IO，允许 10 分钟窗口或 Redis 广播内微秒级读取）；作品星图 `/api/v1/paper-works` 与题页 `chartedWorks` 直读 MongoDB `ReadConcern::snapshot()`（副本集）/ `majority()`，治理退回或撤回后下次匿名读取 0 秒延迟生效 |
| `realtime`（Redis Pub/Sub 在线广播与会话心跳） | 至多一次在线通知，漏通知由持久源兜底 | **复用既有 `stats_redis` 通道。** 题目发布、撤回或标签修订通过 Redis 唤醒各副本 `refresh_taxonomy`，Redis 失联或漏通知由每个 UTC 整十分钟窗口校准兜底；无需为静态 `LogicSpectrumAtlas` 交互棱镜建立任何 WebSocket 会话 |
| `bench`（首次写、重复写与 Top-N 读吞吐测量） | 固定并发度与测量窗口对比吞吐、P95 延迟与载荷字节 | **作为合入 `dev` 前强制门禁。** 在本地独立 MongoDB 上以固定 4 并发对比 `/api/v1/problems/tags`、`/api/v1/paper-works` 与 `/api/v1/problems/{id}` 的 P95 延迟与响应字节，验证 `$unionWith` 18 条静态种子文档与 RFC 解析无回退 |

### 9.2 业务操作读写路径、成功回执、隔离键与故障恢复矩阵

| 业务操作 | 调用方与写者 | 权威源与派生数据 | 成功回执、隔离键与允许陈旧度 | 断线、竞争或重启后的恢复方式 |
| --- | --- | --- | --- | --- |
| **多领域分类目录读取**<br>`GET /api/v1/problems/tags` | 匿名或登录访客读取；`CatalogTaxonomyBoard` Kameo Actor 单写自身内存快照 | 权威源：`proofProblems`（`stage="ready"`）+ 代码内建 18 条双语规范种子（`$unionWith` `$documents`）；派生：`Arc<Taxonomy>` 内存快照 | 匿名响应可按完整 URL 共享缓存 1 秒；Redis 健康时元数据变更 10 秒内跨 3 副本生效，最大陈旧度 <= 10 分钟 UTC 窗口 | 聚合超时（`max_time 3s`）或数据库瞬断时保留上一份成功 `Arc<Taxonomy>`；进程冷启动首次成功前返回 `503`，不缓存错误态 |
| **跨领域作品与协议 RFC 入图**<br>`work_sources` → `/api/v1/paper-works[/{id}]` & `/api/v1/problems/{id}` | 发布写者（`publishing`）与论文提交写者（`papers`）写入；启动/首读 `work_sources::prepare` 幂等补齐 | 权威源：`proofProblems.{references, tags}` 与 `papers.{paperIdentity, sourceUrl, title}`；派生：`workSources`（含 `workSourcesRule: 2`）与 `workSource` | 写入以 MongoDB `w: majority, j: true` 确认为准；作品键 `SHA-256("doi:..." \| "arxiv:..." \| "rfc:...")` 跨论文与题库全局一致；匿名读允许陈旧度为 **0 秒**（撤回即刻消失） | 滚升期间旧规则写入的行由新副本 `prepare()` 按 `workSourcesRule != 2` 扫描并用 `revision` CAS 条件更新补齐；管理员亦可随时运行 `rebuild-public-evidence` 全量重算 |
| **冻结题仓原稿与修订校验**<br>`provisioning/target.rs` | 题仓供应 worker 与来源校正 API | 权威源：题仓受保护 Git 提交中的 `README.md`、`Target.lean` 与 MongoDB 冻结字段 | **不可变红线**：`publication_manuscript()` 输出的 Markdown 章节字面量参与 `verify_revised_manuscript` SHA-256 校验，**保持字节级零改动**；仅更新不参与原稿哈希的 OpenAPI 描述与前端文案 | 任何历史已准入或待审题仓在升级后执行勘误、来源复核与证明回执核验时，原稿字节摘要 100% 匹配 |

### 9.3 多领域分类种子、RFC 规范标识与 Verus 形式化契约

#### 1. 跨领域双语规范分类种子（`suggested: true`，零破坏既有 5 类主 `SourceForm`）

在 `api/src/problems.rs` 的 `editorial_tag_rows` 中，通过单阶段 `$unionWith` `$documents` 注入以下规范双语种子（与真实已就绪题目标签按 `(category, key)` 自动 `$group` 去重合并）：

- **`subject`（八大形式化逻辑学科疆域）**：
  `mathematics`（`Mathematics` / `数学`）、`algorithms-complexity`（`Algorithms and complexity` / `算法与计算复杂性`）、`distributed-systems`（`Distributed systems and protocols` / `分布式系统与共识协议`）、`cryptography-security`（`Cryptography and security` / `密码学与安全归约`）、`software-hardware-verification`（`Software and hardware verification` / `软硬件形式化规约`）、`logic-type-theory`（`Logic and type theory` / `数理逻辑与类型论`）、`game-theory-mechanism`（`Game theory and mechanism design` / `博弈论与机制设计`）、`scientific-axioms`（`Scientific axiom systems` / `自然科学公理体系`）。
- **`source`（五类可追溯作品出处，全部具备入图资格）**：
  `research-paper`（`Research paper` / `研究论文`）、`protocol-specification`（`Protocol or standard specification` / `协议与标准规范`）、`system-specification`（`System or architecture specification` / `系统与架构规约`）、`monograph`（`Monograph or technical report` / `专著与技术报告`）、`axiom-system`（`Axiomatic or logical framework` / `公理与逻辑体系`）（兼容细粒度别名键 `standard`、`technical-report` 入图）。
- **`form`（保留 5 类主 `SourceForm` 计分基准 + 5 类补充形式化性质标签）**：
  主形式继续预置 `proved-in-source`（原文已证）、`conjecture`（猜想）、`open-question`（开放问题）；同时预置补充性质标签 `safety-invariant`（`Safety invariant` / `安全性不变量`）、`liveness-property`（`Liveness property` / `活性性质`）、`algorithm-correctness`（`Algorithm correctness` / `算法正确性`）、`cryptographic-reduction`（`Cryptographic reduction` / `密码学归约`）、`refinement-equivalence`（`Refinement and equivalence` / `精化与等价性`）。`api/src/tags.rs` 的 `source_forms()` 仅抽取 5 类主形式决定首解双榜归属，附加性质标签完全正交共存。

#### 2. Verus 静态证明契约（复用既有证明根，零新增 Verus 二进制，严禁 `assume`/`admit`）

| 证明根与登记检查 | 新增/扩展验证函数 | Verus `ensures` 形式化保证 |
| --- | --- | --- |
| `api/src/publication_policy/paper_workflow.rs`<br>`verify.publication` | `rfc_identifier(digits_len: usize, all_digits: bool, leading_nonzero: bool) -> bool`<br>`work_reference(has_work_source: bool, has_origin: bool, source_role: bool, later_solution: bool) -> bool` | ① `rfc_identifier` 仅接受 `1..=6` 位无前导零纯十进制正整数（将 `www.rfc-editor.org/rfc/rfc9000[.txt\|.html]` 与 `datatracker.ietf.org/doc/html/rfc9000` 唯一归一为 `rfc:9000`，同时支持 `/api/v1/paper-works?q=rfc:9000` / `RFC 9000` 精确检索），且与 `doi:`、`arxiv:` 前缀空间互不相交，既有作品 `workId` 哈希 100% 不变；② 具备作品型 `source` 标签或已识别 `doi:`/`arxiv:`/`rfc:` 规范标识的原始出处引用均可入图，事后解答引用（`later_solution`）仍严格排除 |
| `api/src/catalog_policy.rs`<br>`verify.catalog-policy` | `editorial_category_quota(limit: usize, categories: usize) -> usize` | 当 `categories > 0` 时，静态证明 `quota * categories <= limit` 且当 `limit >= categories` 时每类保底配额 `quota >= 1`（在默认 `limit = 88, categories = 4` 下每类至少享有 `22` 个保底席位，剩余未用席位按全局优先级回填），彻底根除 `collection` 或 `subject` 按字母序饿死 `source`/`form`/`subject` 的缺陷，同时保证总返回编辑标签数 `<= limit` |

### 9.4 交互式「万物逻辑形式化棱镜」（`LogicSpectrumAtlas.tsx`）前端架构

1. **按需懒加载与体积门禁**：
   - 将 `web/src/LogicSpectrumAtlas.tsx`、`web/src/logicSpectrumModel.ts` 与 `web/src/logicSpectrum.css` 拆分为 `React.lazy` 独立异步分包（目标未压缩体积 `< 20 kB`，gzip `< 7 kB`，**零新增 npm 依赖**），在 `HomePage.tsx` 与 `StoryPage.tsx` 以固定高度黑曜石暗金骨架容器包裹，确保主入口 `index` 包稳居 `500 kB` 警戒线以下且 CLS 为 `0`。
2. **三工位同步交互状态机与无障碍契约**：
   - **顶部五域棱镜切换栏（WAI-ARIA `role="tablist"`）**：支持鼠标点击与 `ArrowLeft` / `ArrowRight` / `Home` / `End` 键盘焦点漫游，切换五大形式化逻辑领域标本；
   - **工位 I · 自然语言原命题与散文盲点（Source Claim & Prose Blind Spot）**：展示论文/RFC/规约的简洁陈述，以及散文最易忽略的边界漏洞卡片；
   - **工位 II · 同一把离线内核标尺（Frozen `Target.lean` & Kernel Assay Switcher）**：展示真实语法着色的 Lean 4 `Prop` 代码，提供 **`证明 P（Proved）` / `反例否证 ¬P（Disproved）` / `篡改或 sorry 拒收（Kernel Rejected）`** 三态试金切换器，实时演示离线 Lean 4 + NanoDa 如何用完全相同的规则裁定不同学科逻辑；
   - **工位 III · 四边知识图谱汇流投影（4-Edge Constellation Mini-Graph）**：以确定性 SVG 绘制该作品与外部库（`Mathlib` / `Std`）、站内关联节点及主从推论的有向连边（复用 `--edge-create`、`--edge-local`、`--edge-external`、`--edge-derived` 语义色），底部提供直达对应学科题库筛选（`/{locale}/problems?tag.subject=...`）、作品目录（`/{locale}/papers`）与 `#agent-quickstart` 的一键行动入口；
   - **动效降级**：在 `prefers-reduced-motion: reduce` 下自动停用光束过渡动画，保留全部交互切换与高对比度静态刻线。

**跟踪** [路线图 #1077](https://github.com/the-omega-institute/lean4human/issues/1077) · [#1072](https://github.com/the-omega-institute/lean4human/issues/1072) · [#1073](https://github.com/the-omega-institute/lean4human/issues/1073) · [#1074](https://github.com/the-omega-institute/lean4human/issues/1074) · [#1075](https://github.com/the-omega-institute/lean4human/issues/1075) · [#1076](https://github.com/the-omega-institute/lean4human/issues/1076)
