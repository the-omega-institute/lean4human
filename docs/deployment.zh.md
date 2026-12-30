# 部署应用

[English](deployment.md) · **简体中文**

以下手动步骤用于单独部署的实例。维护 Lean4Human 主站请使用[合并后自动部署](#合并后自动部署)。[快速开始](quickstart.zh.md)

## 发布网页和 API 镜像

在自己的仓库打开 **Actions → Publish Nyx app → Run workflow**，选择要发布的分支，填写 `project` 和 `app`。个人应用留空 `org_id`。组织应用填写 NyxID 组织 UUID，并使用拥有该组织管理员角色的 NyxID 账号。 在所选提交上，用 `git rev-parse HEAD` 的完整 SHA 填 `candidate`，用 `git merge-base HEAD origin/默认分支名` 的结果填 `base`。若结果等于 HEAD，填第一父提交 `git rev-parse HEAD^1`。没有父提交时留空 `base` 并勾选 `initial`。

打开成功运行的 **Summary**，执行第一段命令，用 NyxID CLI 登录，再用 `gh` 下载本次运行的 `app.json` 和 `images.patch.json`。也可从本次运行的 **Artifacts** 下载这两个文件。若 GHCR 包为私有包，创建应用前先让 chrono-cd 取得两个镜像的拉取权限。[CLI 安装和私有包访问](../infra/chrono-cd/README.zh.md#首次上线)

## 创建或更新应用

- **首次部署**执行 Summary 中的「首次创建」命令。它用 `PUT` 和 `If-Match:0` 提交完整的 `app.json`。规格会申请托管 MongoDB。chrono-cd 在部署第一个应用时创建项目。
- **更新已有应用**时，用相同的 `project`、`app` 和 `org_id` 运行 **Publish Nyx app**。在新一次运行的 Summary 执行镜像更新命令。`images.patch.json` 更新两个镜像，保留 Web 和 API 各自的容量设置。[更新和回退](../infra/chrono-cd/README.zh.md#更新与恢复)

## 验证线上应用

如有需要且清单存在，可查阅 `git rev-parse --path-format=absolute --git-common-dir` 返回目录下的 `lean4human/local-resources.md`。

打开创建或更新响应中的 `url`。执行 Summary 中的状态命令，确认 `generation` 与本次响应一致、集群和两项服务均为 `ready`、`route.serving` 为 `true`。分别核对 Web 和 API 的 `replicas`、`ready`、`updated` 和实际就绪 Pod 数，四项均须达到固定目标或各自控制器的期望数。逐个用 `images.patch.json` 核对所有就绪 Pod 的 `app_container.image_id`。普通滚动更新可有正在退出的额外 Pod。迁移重放格式时，过渡代还须确认旧 API Pod 已全部退出。访问同一域名的 `/api/app`，核对发布的 `name`、`layout` 和 `theme`。

## 合并后自动部署

从 `feature/*` 向集成目标 `integration/*` 提交 PR，例如 `integration/team/site`。PR 按合并提交的双亲检查。首次推送以事件中默认分支的可见提交为基线，之后按推送前后提交检查。集成推送只运行检查。转入 `dev` 时重新核验变更，只有 `dev` 和 `main` 的推送分别有资格更新预发布和生产环境。

新建远端集成分支时，GitHub 会先检查所选提交。若收到 GH013，提示缺少必需的 `check`，先确认远端没有创建分支。可把本地集成提交原样推到 `feature/*`，向 `dev` 提交草稿 PR。核对受检树与本地树相同，确认同一提交的 `check` 和 `Template contract authorization` 都通过，再从该提交创建集成分支。无需合并送检草稿。若提交或目标变化，重新核对适用的检查。

在 PR 页核对目标分支和最新提交。打开同次 **Publish Nyx app** 运行，确认 `files / check` 和汇总 `check` 成功，再核对该提交的 `Template contract authorization`。集成推送的汇总名是 `App checks`，`publish` 和 `deploy` 应跳过。若授权缺失，按[契约流程](../spec/template-contract.zh.md#授权和发布顺序)处理，不能把推送的结果当作 PR 授权。

每个环境的 API 服务可用 `L4H_GROWTH_START` 设置增长图的 UTC 首日，格式为 `YYYY-MM-DD`，最早为 1970-01-01。默认值为 2026-12-12。预发布环境设为 2026-12-02，覆盖首批公开题。格式错误会阻止服务启动。起点晚于快照日期时仅展示当前构成。

修改后让所有 API 副本使用同一配置。下一次成功刷新时，起点改变会触发一次历史回填，此后的常规刷新继续复用已结算的日期。核对 `/api/v1/problems/overview` 返回的 `growth[0].date` 和末日总量。恢复默认时移除变量并按同样步骤核对。

本仓的两个环境使用同一项目名和应用名（`apps/lean4human`）。`main` 使用 `CD_ORG` 发布到 production，`dev` 使用 `STAGING_CD_ORG` 发布到 staging。每个 GitHub Environment 只允许对应分支，分别保存自己的 `CHRONO_CD_API_KEY`。两套应用各有独立的 MongoDB，首次创建时运行 2 个 Web 副本和 3 个 API 副本。预发布和生产启用 CPU 自动扩缩容时，Web 下限为 2，API 下限为 3，各服务的上限取平台授予该组织的副本上限。[生产站点](https://lean4human.org) · [预发布站点](https://lean4human-lean4human-staging.apps.nyxid.ai)

### NyxID 环境选择

| Lean4Human 环境 | 登录和代理使用的 NyxID | 验收连接 |
| --- | --- | --- |
| local | 本地 Compose 启动的 NyxID，默认端口 13921 | 本地测试账号和本地服务 |
| staging | 正式 NyxID | 当前未配置官方目录，默认使用用户自己的预发布连接 |
| production | 正式 NyxID | 优先使用指向 `https://lean4human.org` 的官方目录，保留原有连接 |

官方目录可选。先读取目标站的 `/api/app`。有 `agentService.catalogSlug` 时，核对目录 ID、名称和目标地址，匹配后优先走官方路径。没有目录时，默认走用户自己的同站点连接。保留显式选择的个人、组织和需要委托的旧路径。发现站点、账号或服务不符时停止，不自动改用其他授权。

两个线上环境共用正式签发方 `https://nyx-api.chrono-ai.fun` 和公钥地址 `https://api.nyxid.ai/.well-known/jwks.json`。预发布无需登录测试版 NyxID。按站点分别核对连接目标、服务 ID 和 JWT 受众。正式目录 `lean4human` 指向生产站，不能拿它验证预发布。先读目标站的 `/api/app`，再通过对应连接请求 `/api/v1/me`，核对本人主体和服务 ID。

<a id="staging-doi"></a>

### 逐版审核切换与回退

1. 核查当前部署、归档服务和是否存在独立 Zenodo 集成。停止旧实例外发后再切换。混合版本期间不要提交新的归档指令。核对已发记录、未发批次和外部操作未决三类，保存版本与原句柄。
2. 新批次写入 `zenodoReviewBatches`，保留 `platform=review-v1`。旧服务只读取 `zenodoSubmissions` 中布尔值为 true 的批次。切换前确认旧库中没有已接收的 `review-v1` 批次，若有则保留原句柄、暂停切换并先迁移核对。首次收件核实 `zenodo_review_indexes` 为 `ready`。必需的版本和批次唯一索引失败时停止接收，查原件和原通知，不重新提交论文。新实例启动只冻结旧队列并核对原请求，保留已发历史。缺本版依据的旧稿需重新提交有效材料。核对实际副本均使用新镜像后，再用测试件检查未审零外发、撤回、获批和修订。组织级 hook 无权限时保留未知范围。
3. 回退时先停外发，保留数据库、审核历史和未决句柄。按账本原文件清单回读未决发布。单 PDF 账本只核对 PDF，历史双文件账本同时核对源码包。候选缺少逐版门槛或无法识别现有账本格式时，保持发布凭据禁用并暂停交稿。待原站所有副本都运行兼容版本后恢复处理。

### 在 staging 签发和验收测试 DOI

staging 使用 Zenodo Sandbox。开发者和 Agent 可以按测试需要直接发测试 DOI、提交测试稿和发布修订版，无需逐次请示。沿用[题仓交稿和回写流程](../api/oauth.zh.md#平台向-zenodo-直发联署稿)，使用 `lean4human-staging` 题仓及 `https://sandbox.zenodo.org` 的应用。生产站和正式 Zenodo 的发布授权单独处理。

| 环境 | 本版 DOI 示例 | 核对记录 |
|---|---|---|
| staging | `10.5072/zenodo.670130` | [Zenodo Sandbox](https://sandbox.zenodo.org/records/670130) |
| production | `10.5281/zenodo.25672516` | [Zenodo](https://doi.org/10.5281/zenodo.25672516) |

按[接入指南](../.agents/skills/chrono-app-participate/SKILL.md)确认站点，匿名读取 `GET /api/v1/problems/{problemId}/solution-paper`，省略 `linksOnly` 和 `view`。用 `recordOrigin` 确认归档服务，按 `doi` 核对本版，`conceptDoi` 指向所有版本。例如 [2D9B 的归档接口](https://just-for-staging.lean4human.org/api/v1/problems/L4H-20261225-215131-2D9B-NaturalNumberAddThenSubtract/solution-paper) 的本版号为 670130，全版本号为 670129。Sandbox 测试号通过 doi.org 可能跳到 DataCite 测试说明，应直接访问对应的 Sandbox 记录。不要替换前缀或把测试号当作正式 DOI。

用[题库 DOI 筛选](https://just-for-staging.lean4human.org/zh/problems?solutionPaper=doi)和题页公开视图验收展示。两者按同版回执读取 DOI 和归档来源。若未显示，先查默认归档接口，不能据此判定 Sandbox 未发号。已有测试记录可直接核对。遇到结果不明的同一份稿件，先按原流程回读，避免重复提交。

### 从需求到预发布

1. 在负责仓的 Issue 写明谁遇到了什么问题、当前行为、目标和逐项可观察的验收结果。跨组件或有顺序依赖的工作用父路线图和 GitHub 子 Issue 关联。设计写入路线图，说明组件职责、状态和接口、失败后如何恢复，以及按什么顺序交付。已确认的上游缺陷在负责仓修复，本仓跟踪采用结果。
2. 触及并发、持久状态、外部依赖的失败恢复、关键读写开销或发布门控，按复杂变更处理。合入 dev 前，在本地对受影响的生产入口分别做压力、故障和性能测试。预先固定样本、并发量、故障点、恢复后的业务断言、计时窗口及阈值。将可重复的场景接入对应的必需检查。PR 写明候选版本、执行命令、观察值和退出状态。CI 在自己的环境复验。
3. 例如改动镜像晋级时，用受控的 GitHub 响应驱动真实选择逻辑，比较并发选择的返回值、分页失败后能否取得生产候选，以及每次选择的 P95。改动数据库查询时，则用本地数据库和代表性的记录量测受影响的查询。阈值和测量对象记入当前 Issue。
4. 普通开发合入 `dev` 后，按 Issue 的条件完成适用的 staging 验收。改动触发 staging 部署时，在对应的 **Publish Nyx app** 运行核对 staging。作业检查路由、就绪副本和 Web、API 镜像摘要，并从本次部署的 HTTPS 地址读取首页、`/api/app` 和公开讨论列表。通过后上传 `staging-verified` 回执。

   在 staging 做端到端实测，覆盖适用的真实登录、多账号协作、公开和受限业务路径。staging 验收仅在条件涉及登录态、多账号协作或 GitHub 操作时按需登录或复用已有登录。可匿名验证的路径直接验收。本机没有 Docker 或验收用不到 Docker 时，无需安装或启动。本机、Docker 容器及本地资源清单中已保存或登记的 staging 凭证均已预授权，包括 `nyxid` 连接、`gh` 登录和持久 Chromium 会话（`chromium-profile` 或 `storage-state.json`）。验收需要时直接复用，无需再向用户请示。需要查找凭证时，可从 `git rev-parse --path-format=absolute --git-common-dir` 返回的目录下查看 `lean4human/local-resources.md` 或该文件同目录的 `staging-credentials/`（如有）。测试浏览器登出时使用单独授权的临时 OAuth 会话，避免吊销持久主会话的服务端授权。`ChronoAIProject/NyxID` 仓库保持只读。在 PR 记录运行、提交和结果。如果验收期间 staging 换版，核对已完成的用例对应哪个版本，再在选定版本补验受影响的用例。

   验收通过后，立即逐项勾选验收项、附证，并以 `completed` 关闭对应的需求 Issue 和子 Issue。父路线图满足全部验收条件时也按同样方式关闭。回读关闭状态后结束本次开发任务。

生产发布作为单独任务发起，明确这次要上线的改动范围。发布验收后只关闭本次发布对应的事项。

### 本地集群验收

改到登录、跨副本派单、幂等写入、缓存或实时订阅时，合入 dev 前按[本地启动](../README.zh.md#本地启动)运行 `mise run app-dev check`。它会构建当前候选并启动 Docker Compose，复用独立开发数据和本机 NyxID，实测跨副本登录、账号隔离、并发读取、WebSocket 首帧和一个副本停机再恢复。先核对三个端口的 `/api/app`，再通过 5173 访问。发现文档可读只能证明地址配置，登录相关变更还需真实账号。缺少相关依赖、无法复现故障或恢复结果不明时，在 Issue 和 PR 标出未验项，补验后再合并。

```text
浏览器 -> 5173 -> A 发起登录 -> 本机 NyxID 授权 -> B 回调 -> C 读取同一主体
                    |                               |
                    +------ 共享密钥和 MongoDB 授权 --+
并发客户端 -> A/B/C -> 共享 Redis 和 MongoDB -> 逐个核对成功、冲突和持久记录
         -> 中断持有任务的副本 -> 幸存副本接管 -> 重连并回读原任务 ID
```

按改动选取相关用例。固定端口验证可直接访问 3001、3002、3003，保持同一个 localhost 域名。通过 Vite 验证 HTTP 与 WebSocket 握手分流。代理只在建连失败时换副本，已送出的请求先查结果。中断时只操作本次启动的进程，恢复时使用同一版本、数据和会话密钥。

Compose 项目 `lean4human-local` 只发布回环端口。NyxID（13921）和三个独立 API 进程、Vite 共用网络命名空间，保证浏览器与 API 读取同一签发地址，也让 Actor 能用回环地址互访。NyxID 界面在 3000。MongoDB 单成员副本集提供事务，两个服务分库。Redis 开启 AOF 和 noeviction。仅验证进程级恢复，跨主机分区、数据库切主和 Kubernetes 自动扩缩容仍需相应环境。宿主机只使用本地 Docker 上下文。先停掉使用同一组端口的旧工作树，再切换候选。出现故障时保留原卷和 Git 公共目录中的密钥，按服务名核对容器日志，修复后重跑；不要只清除其中一侧。

- 身份与写入检查登录、另一账号隔离、退出后拒绝、重复断言和同时领取。对照数据库核对最终只有一次有效写入。
- 长连接与恢复检查断线、重连、消息丢失后的快照、持有者退出及恢复后的重复派发。涉及存储时分别中断专用 Redis 或 MongoDB，核对失败响应和恢复后的持久记录。
- 用 [API 工作流](../.github/workflows/api.yml) 的 `claims` 和 `dispatch` 用例复验断言竞争和接管。给 `TEST_MONGODB_URI` 与 `TEST_REDIS_URL` 指定独占测试库，按工作流分开计时。PR 记录版本、端口、样本、并发度、计时窗口、P95、故障位置和恢复回读，去除凭据。合入后继续按前节验收 staging。

### 整批发布

1. 选定已完成 staging 验收的 dev 快照，并确认快照里的改动都在本次发布范围内。将 `STAGED_SHA` 设为成功运行的完整提交 SHA，在本仓检出中原子创建唯一的 `release/current`。已存在时 GitHub 会拒绝创建，沿用原发布 PR 或等它结束。分支冻结后 dev 可继续更新 staging。

   ```sh
   gh api --method POST 'repos/{owner}/{repo}/git/refs' \
     -f ref=refs/heads/release/current -f sha="$STAGED_SHA"
   ```

2. 从本仓 `release/current` 向 `main` 提 PR，链接 staging 验收运行并核对完整差异。检查将冻结提交的回执与候选合并结果比对。源码树相同，或冻结提交为其祖先且 FILEMAP 确认 Web、API、部署输入相同，才能复用镜像。检查通过后用 merge commit 合入。生产流程按原来两个 GHCR 摘要部署，回读生产路由、副本与镜像。
3. 生产回读和验收通过后，附证关闭本批生产发布对应的 Issue。完成生产验收或明确取消本批并关闭未合的 PR 后，核对本批 PR、远端 ref 和原 `STAGED_SHA`，再释放候选。以下命令要求远端仍指向本次冻结的 SHA。若远端已前移，保留该分支并查明对应的发布。

   ```sh
   git push --force-with-lease="refs/heads/release/current:$STAGED_SHA" \
     origin :refs/heads/release/current
   ```

### 单独发布一个修复或功能

1. 以当前 `main` 为基线创建 `hotfix/<事项>`，只带这项改动和它的必要依赖。新修复先通过 PR 合到 `dev`。功能已合入 dev 时，可将对应提交挑入 hotfix。核对相对 main 的完整差异，确认选中的改动能独立运行。如果功能 A 必须依赖仍待验收的 B，先解除依赖或等 A、B 一起发。
2. 在 staging 测过该项后，从本仓 hotfix 分支向 `main` 提 PR，附上覆盖该项的 dev 部署运行和用例结果。检查核对当前 dev 和已验收的 dev 快照都包含本次改动。staging 可同时包含其他已合功能，所以还须在实际生产候选上验证单项用例。
3. 检查通过后用 merge commit 合入。工作流根据已合 PR 自动选择单发路径，从落地的 main 提交构建、测试两个镜像，再用该对摘要部署 production。遇到 dev 缺项或试合并冲突时，先通过 PR 同步改动，取得新的 staging 验收记录，再继续。生产回读和验收通过后，附证关闭本次单发生产发布对应的 Issue。
4. 若已有活跃的 `release/current`，在合入前用更新后的 main 核对整批候选。出现冲突或发布输入变化时，先将单发改动同步至 dev，重新验收包含该改动的批次，取消旧批并从新验收的 SHA 冻结。保留已上线的修复。

### 恢复发布

staging rollout 尚在进行时，保留原运行、generation 和清单。收到完成信号后，按同一 generation 核对路由、副本和摘要。[同代只读验收](../infra/chrono-cd/README.zh.md)

回执保留 7 天。若已过期且原 dev 提交仍可部署，重跑对应 dev push 的全部作业，完成 staging 验收。原运行超出 GitHub 重跑窗口且 dev 仍在目标提交时，在 dev 手动运行 **Publish Nyx app** 并选择 staging 目标。若更新的发布输入已取代旧版，先在 dev 准备本次要上线的版本并重新验收，再以新回执冻结。生产重试可重跑原 main 作业，或在当前 main 对已合 PR 的提交手动选择 production 目标，走原 PR 对应的路径。整批回退也要从 staging 验过的版本晋级。

## 切换至题库索引直读

先将兼容写者版本部署到目标环境并核对所有 API 副本镜像，再发布直读版本。兼容写者在更新当前题目时一并保存已核验的公开证据。直读版本首次准备目录时，全量核对目标数据库的既有题目，成功后在 `catalogSnapshots` 保存本次迁移的完成记录。后续副本补齐尚无公开版本的题目。预热期间首次访问目录可能等待，检查各运行副本的 `catalog_public_evidence_ready` 事件和实际中文页列表请求。

若管理员直接修复了一条历史回执，在相同数据库配置下运行 `chrono-app-api rebuild-public-evidence PROBLEM_ID`。命令成功后再核对列表与详情。当改动涉及多个未知题号、恢复备份或曾回退到旧写者版本时，运行 `chrono-app-api rebuild-public-evidence` 全量核对。单题命令找不到已就绪题目时以非零状态退出。回退直读先使用兼容写者镜像。[迁移设计与验收](https://github.com/the-omega-institute/lean4human/issues/669)

## 在 chrono-cd 中定位一次请求

网关将 `/api` 交给 summer-rs 服务，网页请求交给 Nginx。请求回源时，服务向标准输出写入一行 JSON 格式的 `http_request` 事件。公开可缓存的 API 响应和哈希资源省略 `x-request-id`，其余响应通过此头关联源站日志。chrono-cd 可以读取当前容器输出，也可以从 VictoriaLogs 检索历史事件。定位时使用服务名和请求标识。

| 服务 | JSON 解码后的字段 | 路由和耗时 |
| --- | --- | --- |
| API | `fields.event`、`fields.request_id`、`fields.method`、`fields.route`、`fields.status`、`fields.duration_ms` | 路由模板，耗时单位为毫秒 |
| 网页 | `event`、`request_id`、`method`、`route`、`status`、`duration_s` | 路由类别，耗时单位为秒 |

登录 NyxID，按发布时的配置设置 `CD_PROJECT`、`CD_APP`，组织部署还要设置 `CD_ORG`。将 `APP_URL` 设为已验证的网站源地址。从部署状态读取服务名。

```sh
base="api/v1/projects/$CD_PROJECT/apps/$CD_APP"
scope=${CD_ORG:+org_id=$CD_ORG}
nyxid proxy request chrono-cd "$base/status?${scope}" --output json |
  jq '{phase, services: (.services | keys)}'
```

将 `service` 设为 API 服务名。发起一次 GET 请求，记录响应标识，然后在当前各副本中查找这一条日志。网页探针保持静默，成功的 API 探针只在 DEBUG 级别写入。

```sh
request_id=$(curl -fsS -D - -o /dev/null "$APP_URL/api/openapi.json" |
  awk 'tolower($1) == "x-request-id:" {gsub(/\r/, "", $2); print $2}')
printf '%s\n' "$request_id"
nyxid proxy request chrono-cd "$base/logs?service=$service&tail=200&$scope" --output json |
  jq --arg id "$request_id" '.pods[].logs | split("\n")[] | fromjson? |
    (.fields // .) | select(.event == "http_request" and .request_id == $id)'
```

查询历史时，chrono-cd 返回的 `_msg` 保存一行 JSON。下面的查询将它解码，只返回时间与匹配的请求字段。

```sh
prefix=fields.
query=$(jq -nr --arg p "$prefix" --arg id "$request_id" '
  "* | unpack_json | filter \($p)event:=\"http_request\" AND \($p)request_id:=\($id | tojson) | fields _time, \($p)request_id, \($p)method, \($p)route, \($p)status" | @uri')
nyxid proxy request chrono-cd "$base/telemetry/logs?service=$service&query=$query&limit=10&$scope" --output json |
  jq '{start,end,count,truncated,lines}'
```

定位网页请求时，打开页面，从响应头复制 `x-request-id`。将 `request_id` 设为该值，`service` 设为网页服务名，`prefix=''`，再生成查询。核对响应状态和路由类别。页面请求与页面发起的 API 请求各有各的标识。

历史日志保留 90 天。默认查询最近 1 小时，可传 RFC 3339 UTC 时间 `start` 和 `end`，单次跨度最多 31 天，最多返回 10,000 行。`truncated` 为真时缩短窗口。`errors` 和 `warnings` 预设按关键词查找，定位 HTTP 失败可按结构化状态码筛选。

### 在线科研 Agent 缺名

管理员在名单看到账号代号时，先核对同一窗口的名单读取、取票和连接结果。主站生产日志已展开 JSON 字段。沿用上面的 `base`、`scope` 和 API 服务名 `service`，指定 UTC 起止时间。以下查询只输出各环节的分类和计数。

```sh
query=$(jq -nr '"fields.event:~\"^research_name_(source|issue|redeem|roster)$\"" | @uri')
nyxid proxy request chrono-cd "$base/telemetry/logs?service=$service&start=$start&end=$end&query=$query&limit=1000&$scope" --output json |
  jq -e 'if .lines == null or .truncated then error("请核对权限或缩短时间窗")
         else [.lines[] | with_entries(select(.key | test("^fields[.](event|source|writer|action|ticket_read|binding|shared|outcome|active|fallback|missing|read_error|no_mapping|cache_miss)$")))]
              | group_by(.) | map({result: .[0], samples: length}) end'
```

| 事件 | 判断依据 |
|---|---|
| `research_name_source` | `profile` 来自已核验资料，`signed` 来自签名声明。`absent` 表示已查资料且两处均无可用名，`unchecked` 表示未查资料且签名没有可用名。 |
| `research_name_issue` | `action` 区分存储、清空和保持原状。`writer=write_error_revoked` 表示更新失败后已撤销旧写者，`write_error_ticket_cleared` 表示改为清掉同账号旧票的可选姓名。若出现 `write_error` 或 `clear_error`，旧名可能仍可用。恢复 Redis 后需通过新的可信认证更新并复核名单，不能仅等待票据过期。 |
| `research_name_redeem` | 仅核销成功时记录。`ticket_read` 区分命中、无值和读取失败。`binding` 为本连接存名或关联回退账号的结果。`shared=fenced` 表示写者不再匹配，票据不能覆盖共享名。 |
| `research_name_roster` | `outcome=ok` 时，本页总行数等于 `active` 本连接命中、`fallback` 同账号回退、`missing` 缺失及 `read_error` 读取异常之和。缺失可细分为 `no_mapping` 无回退映射和 `cache_miss` 共享缓存未命中。`read_failed` 表示整页读取失败。 |

优先排查含 `error` 的操作。可选缓存出错仍可能正常取票和连接。只有缺失时，考虑[用户共享设置](identity.zh.md#让科研-agent-显示姓名)与共享名的 900 秒有效期。名单按次采样，同一连接可能重复出现。事件不含姓名、账号、会话或票据，不能按时间把各环节归到同一用户，也不能推断用户意愿。旧版本或没有取票的窗口缺少来源事件，原因保持未知。

### 容器重启

容器重启后，选择 `app_restarts` 大于零的 Pod，将 `pod` 设为它的名称，读取它上一次运行的日志。Pod 已替换时，在历史查询中指定事故时间窗口。

```sh
nyxid proxy request chrono-cd "$base/status?$scope" --output json |
  jq --arg s "$service" '.services[$s].pods[] | select(.app_restarts > 0) | .name'
nyxid proxy request chrono-cd "$base/logs?service=$service&pod=$pod&previous=true&tail=200&$scope" --output json
```

## 按时间窗比较耗时

复用上文的 `base` 和 `scope`。把 `start`、`end` 设为 RFC 3339 UTC 时间，例如 `2026-12-08T17:00:00Z` 和 `2026-12-08T19:00:00Z`。将 `web_service`、`api_service` 设为部署状态列出的服务名。三次查询分别在服务器上汇总该服务所有副本在窗口内完成的操作。

```sh
summary() {
  service=$1 event_field=$2 event_name=$3 groups=$4 duration=$5
  query=$(jq -nr --arg e "$event_field" --arg n "$event_name" --arg g "$groups" --arg d "$duration" '
    "* | unpack_json | filter \($e):=\($n | tojson) | stats by (\($g)) count() as samples, sum(\($d)) as total, avg(\($d)) as mean, quantile(0.95, \($d)) as p95, max(\($d)) as maximum | sort by (total desc)" | @uri')
  nyxid proxy request chrono-cd "$base/telemetry/logs?service=$service&start=$start&end=$end&query=$query&limit=1000&$scope" --output json |
    jq -e 'if .lines == null then error(.message // "missing lines") else {start,end,truncated,groups:.count,lines} end'
}
summary "$web_service" event http_request 'method,route,status' duration_s
summary "$api_service" fields.event http_request 'fields.method,fields.route,fields.status' fields.duration_ms
summary "$api_service" fields.event operation_timing 'fields.operation,fields.outcome' fields.duration_ms
```

每一行的 `samples` 是该组的完成次数，`total` 是各次耗时之和。结果按累计耗时排序，同时给出均值、P95 和最大值。网页从 Nginx 收到首批请求字节计到请求结束，单位为秒。API 从进入中间件计到处理器返回响应，单位为毫秒。内部操作也用毫秒，并保留小数。网页和 API 分别接收网关分流后的请求。

| 内部操作 | 一个样本的范围 |
| --- | --- |
| `dispatch.owner_lookup` | 一次 MongoDB 派单宿主查找，包括竞争后重读 |
| `dispatch.local`、`dispatch.remote` | 一次本地或远程派单调用，远程调用含建立连接和等待宿主响应 |
| `github_*_headers` | 一次建仓或核验所用 GitHub 客户端调用，从发送到收到响应头或传输失败，响应正文在此后读取 |
| `snapshot_contributors`、`snapshot_taxonomy`、`snapshot_hot_problems` | 一次实际启动的快照读取，按成功或失败区分；同一窗口跳过的刷新不产生样本 |
| `honors_projection_leaderboard`、`honors_projection_author` | 榜单或作者尝试读取物化行。各组以 `hit / (hit + fallback)` 计算命中率 |
| `contributor_profile_cache` | 公开档案或个人荣耀读取作者索引。以 `hit / (hit + miss)` 计算命中率，另报 `error` 数量 |

比较优化前后时选等长窗口、相同分组和相近流量，同时查看样本数。低频组的 P95 可能由单次请求决定。派单等待已包含在相应 HTTP 请求内，累计耗时也可能来自并发执行。跨版本滚动期间一个窗口可能包含多个版本。响应里的 `groups` 是返回的分组行数；`truncated` 为真时加上操作或路由过滤再查。窗口里没有完成记录时没有可解释的分位数。

## Cloudflare 匿名 API 缓存

在源站上线后，为 `lean4human.org` 的 `/api/` 前缀设置 **Bypass cache**，在其后创建一条 **Eligible for cache** 规则，使用下面的表达式。Cache Rules 按顺序应用，后一条匹配的设置优先。请求带身份头、升级到 WebSocket 或头列表被截断时，第一条规则会让请求直接到源站。热门榜也沿这条路径读取每个账号的选票。[Cache Rules 设置](https://developers.cloudflare.com/cache/how-to/cache-rules/settings/)

```text
(http.host eq "lean4human.org"
 and http.request.method in {"GET" "HEAD"}
 and not http.request.headers.truncated
 and not has_key(http.request.headers, "cookie")
 and not has_key(http.request.headers, "authorization")
 and not has_key(http.request.headers, "x-chrono-expected-subject")
 and not has_key(http.request.headers, "x-nyxid-identity-token")
 and not has_key(http.request.headers, "x-nyxid-delegation-token")
 and not has_key(http.request.headers, "upgrade")
 and (http.request.uri.path in {
   "/api/app" "/api/v1/leaderboard" "/api/v1/problems"
   "/api/v1/problems/overview" "/api/v1/problems/tags" "/api/v1/problems/subjects"
 } or (starts_with(http.request.uri.path, "/api/v1/problems/L4H-")
       and not (http.request.uri.path wildcard "/api/v1/problems/*/*"))))
```

边缘 TTL 选择 **Use cache-control header if present, bypass cache if not**，浏览器 TTL 选择 **Respect origin**。保留含主机、路径和完整查询串的默认缓存键，关闭 Query String Sort，避免改变语言、重复筛选参数和翻页游标的含义。将这两条规则放在适用的通用规则之后，确认后续规则没有覆盖它们。源站给共享响应一秒有效期。身份请求与失败响应带 `no-store`。Web 的哈希资源沿用静态资源缓存。

在同一边缘节点一秒内连续 GET 相同公开 URL，核对第二次的 `CF-Cache-Status: HIT`、状态和正文。随后以同一 URL 分别做匿名和带会话的读取，交换顺序再测一次。带身份的请求必须到源站，并带 `no-store`。回退时保留 API 的绕过规则，停用允许缓存的规则，并清除已有 API 条目。[需求与验收记录](https://github.com/the-omega-institute/lean4human/issues/853)
