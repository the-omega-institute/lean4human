# 把应用部署到 chrono-cd

[English](README.md) · **简体中文**

派生仓的 GitHub Actions 构建并推送两个 Linux amd64 镜像。首次上线可在本机用自己的 NyxID 登录。配置生产环境后，默认分支由 GitHub Actions 自动更新。仓库里的 `app.config.json` 随 API 镜像发布。

## 首次上线

1. 在自己的仓库打开 **Actions → Publish Nyx app → Run workflow**，选择要发布的分支。填项目名 `project` 和应用名 `app`。个人应用留空 `org_id`。组织应用填写自己的 NyxID 组织 UUID，使用具有该组织管理员角色的账号。项目会随第一个应用创建。 在所选提交上，用 `git rev-parse HEAD` 的完整 SHA 填 `candidate`，用 `git merge-base HEAD origin/默认分支名` 的结果填 `base`。若结果等于 HEAD，填第一父提交 `git rev-parse HEAD^1`。没有父提交时留空 `base` 并勾选 `initial`。
2. 打开成功运行的 **Summary**。复制第一段命令，在本机登录 NyxID，并用 GitHub CLI 下载这次运行的 `app.json` 和 `images.patch.json`。已登录的账号可直接下载。浏览器也可从该运行的 **Artifacts** 下载并解压到 Summary 列出的目录。工件保留 7 天。[NyxID CLI 安装](https://github.com/ChronoAIProject/NyxID/blob/main/skills/INSTALL.md) · [GitHub CLI](https://cli.github.com/)
3. 如果 GHCR 的两个包是私有包，在本机运行 `nyxid connect github --scope read:packages`，连接有包读取权限的 GitHub 账号。公开包可直接部署。该连接取决于平台启用 GitHub 凭据转发。平台也支持在创建请求的本机私有副本里传入 `registry_credential`。
4. 复制 Summary 的 **首次创建** 命令。它带上本次指定的项目、应用和组织，以 `PUT` 提交完整规格。请求头 `If-Match:0` 保护已有应用。出现 `409 stale_generation` 时核对应用名和归属，如果是要升级自己的现有应用，执行更新镜像的命令。
5. 在响应的 `url` 查看应用。以 Summary 中的 **查看本次部署的集群状态** 命令读取 `/status`，确认 `phase: ready`、网页有 2 个、API 有 3 个本次镜像的就绪副本、`route.serving: true`。访问同一域名的 `/api/app` 可核对本次发布的名称、布局和配色。

项目名和应用名接受 1–40 位小写字母、数字和内部连字符。应用名须在个人或组织范围内唯一，平台另有保留名。`nyxid proxy request chrono-cd api/v1/account --output json` 可查看部署权限、配额及组织 ID。

## 代理身份事件存储

代理认证默认使用 MongoDB。部署可通过 `EVENT_STORE_PROVIDER=redis` 选择独立过期键，并通过服务密钥 `REDIS_URL` 指定持久 Redis。生产单发可以在两个已核实的旧格式 API 镜像之间直接更新。API Dockerfile 声明镜像实现的重放格式。变更格式时，先在 staging 验证，再晋级生产。发布器遇到未知格式会在写入集群前退出。首次从旧版晋级时，发布器先部署已验收的过渡镜像，保留 API 自动扩缩配置，按控制器当时的目标副本数核实旧 API Pod 已全部退出，等 66 秒再部署按键镜像。若同一作业需要依次写入两代，过渡代写入后等待 8 分钟，最终代写入后等待 4 分钟，给 15 分钟的作业留出请求和回读时间。若过渡代仍在收敛，发布停止在该代。[配置、升级和回滚](../../api/README.zh.md#断言状态恢复)

## MongoDB

首次创建的规格自动申请 `mongodb` 托管插件。chrono-cd 为该应用开通独立数据库和只能访问该库的用户，将连接 URI 和库名通过 `MONGODB_URI`、`MONGODB_DATABASE` 注入 API 容器。网页通过 HTTP 访问 API。GitHub 无需保存数据库连接凭据。

新建清单为 API 设置 `MONGODB_MAX_POOL_SIZE=8`。每个 API 进程对每台 MongoDB 服务器使用一个连接池。既有应用可以在 API 服务环境中设置正的 32 位整数；更新镜像保留现场值。未设置时仍取 8。0、空值、非整数及溢出会使 API 初始化失败。修改前按拓扑、滚动期间仍连接数据库的进程数和其他客户的占用核算，回退时恢复原值并核对就绪副本。[连接预算与租户能力](../../docs/architecture.zh.md#mongo-pool-budget)

对于尚未接入 MongoDB 的既有应用，把发布 Summary 给出的请求路径设为 `CD_APP_PATH`，包括组织查询参数。将路由为 `/api` 的服务名设为 `API_SERVICE`。在 Bash 中通过已登录的 NyxID 应用所有者账号，一次性添加绑定。

```bash
(
  set -euo pipefail
  generation=$(nyxid proxy request chrono-cd "$CD_APP_PATH" --output json | jq -er '.generation')
  jq -n --arg api "$API_SERVICE" '{
    addons: {mongodb: {}},
    services: {($api): {addon_env: {mongodb: {uri: "MONGODB_URI", database: "MONGODB_DATABASE"}}}}
  }' | nyxid proxy request chrono-cd "$CD_APP_PATH" --method PATCH \
    --header "If-Match:$generation" --data - --output json |
    jq -e '.addons.mongodb | {database, provisioned_at}'
)
```

已配置连续部署的仓库须按更新后的规格刷新部署 Key 的范围，再发布 API。日常替换镜像会保留插件和数据。在应用视图查看 `addons.mongodb.database` 与 `provisioned_at` 可确认开通结果。平台提供凭据轮换操作，会同步重启使用该凭据的服务。删除应用会释放专属数据库用户，删除时显式指定 `purge=true` 还会清除该应用的数据。若首次申请因容量不足返回 `409 conflict`，请与平台维护方核对插件容量。[配置部署 Key](credentials.zh.md)

本地开发执行 `mise run app-dev`，mise 安装 MongoDB 7.0.34，在 `127.0.0.1:27018` 监听，并与 API 和网页一起运行。Ctrl+C 结束进程后数据保存在 Git 忽略的 `.local/mongodb/`。如果已有开发数据库，在运行同一命令前设置 `MONGODB_URI` 和 `MONGODB_DATABASE`。

## 启用自动部署

先完成上面的首次上线。在派生仓库配置以下项目，即可让开发者通过合并 PR 发布应用。

| GitHub 设置 | 填写内容 |
| --- | --- |
| Settings → Rules → Rulesets | 目标选默认分支，要求通过 PR 合入，必需状态检查选 GitHub Actions 的 `check`。先运行一次 PR 即可从列表选择这个检查。 |
| Settings → Environments → production | Deployment branches and tags 只允许 `main`（staging 只允许 `dev`）。在此环境添加 `CHRONO_CD_API_KEY`。按[创建、限制和轮换部署凭据](credentials.zh.md)获取自己应用的部署 Key。 |
| Settings → Secrets and variables → Actions → Variables | 新建仓库变量 `CD_PROJECT` 和 `CD_APP`。`STAGING_CD_ORG` 和 `CD_ORG` 分别填 staging 和 production 的组织 UUID。 |

每个 PR 都会产生 `check`，检查受影响的组件和工程工具。dev 构建并发布镜像到 staging。整批由 `release/current` 向 main 提 PR，晋级这次验收的原镜像。单项由 main 基线的 `hotfix/*` 提 PR，使用核对过的 staging 记录和单发候选的镜像测试。部署作业取得环境锁后按当前 generation 更新，验收后可从 GitHub 的 Deployments → production → View deployment 打开站点。[晋级和恢复](../../docs/deployment.zh.md#合并后自动部署)

本仓的两个环境使用同一项目名和应用名（`apps/lean4human`）。`main` 使用 `CD_ORG` 发布到 production，`dev` 使用 `STAGING_CD_ORG` 发布到 staging。每个 GitHub Environment 只允许对应分支，分别保存自己的 `CHRONO_CD_API_KEY`。两套应用各有独立的 MongoDB，首次创建时运行 2 个 Web 副本和 3 个 API 副本。预发布和生产启用 CPU 自动扩缩容时，Web 下限为 2，API 下限为 3，各服务的上限取平台授予该组织的副本上限。[生产站点](https://lean4human.org) · [预发布站点](https://lean4human-lean4human-staging.apps.nyxid.ai)

### 可选统计 Worker

在需要的环境中按[统计配置](../../api/README.zh.md#可选的参与和题库指标)首次创建 `<服务前缀>-stats`，选择包含该命令的 API 镜像，再同步部署授权。GitHub Actions 仍构建两个镜像。自动部署在同一次更新中给 API 和 Worker 设置相同的 API 镜像摘要，随后校验两个服务，无需定时触发工作流。Worker 保留默认入口，指定 `args: ["stats-worker"]`、单副本、`expose: "none"`、无路由，启用 OTLP 且关闭链路。未创建 Worker 的环境保持原样。手动双镜像补丁不会更新 Worker。回退到没有该命令的旧版本前先移除 Worker 并同步部署授权。

## 更新与恢复

对单独部署的实例，在 **Publish Nyx app** 选择相同的项目、应用和组织。修改 Web 或 API 容量配置后，在下次自动发布前按线上规格刷新已有部署 Key 的精确作用域。固定模式下，Web 目标为 2，API 为 3。对启用自动扩缩容的服务，Key 锁定线上配置的策略与资源。给滚动发布留足组织 Pod、CPU 和内存配额。[刷新已有部署 Key](credentials.zh.md)

下载新运行的规格，再执行 Summary 的更新命令。`PATCH` 更新两个镜像，保留两个服务各自的容量设置。组织应用的 API 同时设置 `NYXID_ORG_ID`。其余环境变量、服务、资源和密钥声明会保留。回退镜像时，用当前发布脚本和仍可从 GHCR 拉取的旧摘要生成更新工件。旧版工件可能会清除自动扩缩容设置。若旧 API 只支持单实例，先将 API 缩至 1 个副本并核对状态，再恢复旧镜像。

自动验收在写入后等待 8 分钟，再读取一次状态。滚动更新时，只要同一代的路由已提供服务、Web 和 API 的更新数和就绪数均达到各自目标（固定时分别为 2 和 3，启用自动扩缩容时取该控制器的期望数），所有就绪 Pod 均运行对应的目标镜像，就允许晋级，即使还有额外的 Pod 正在退出。若同一代仍为 `progressing`，脚本以 75 退出。保留此运行的 `app.json` 和日志中的 generation。平台确认完成后，在原发布版本、目标和凭据环境中执行 `CD_VERIFY_GENERATION=130 cargo +1.97.0 run --quiet --locked --manifest-path infra/chrono-cd/Cargo.toml -- deploy app.json`，将 130 换为原代次。命令只读，应用已被替换或镜像与工件不符时会退出。

请求超时或返回 apply 错误时，先按本次运行 Summary 给出的路径查询应用及 `/status`。应用视图中的 `spec.services` 给出期望镜像，状态里的 `pods[].app_container.image_id` 给出运行中的镜像。用运行的两个摘要核对后再决定是否更新。

## 服务

| 服务 | 首次创建副本数 | 公网路径 | 容器端口 | 探针 |
| --- | --- | --- | --- | --- |
| web | 2 | `/` | 8080 | `/healthz` |
| api | 3 | `/api` | 8080 | `/api/healthz` |

网页使用同源 `/api`，chrono-cd 按最长前缀路由。两个容器使用数字非 root 用户。构建标签记录 Git 提交，部署请求引用本次推送返回的 `@sha256:…`。服务名通常是 `<app>-web` 和 `<app>-api`。长应用名及平台保留的服务名前缀使用从应用名派生的短名，具体以工件内的键为准。

### 排查 GitHub App 调用失败

在 API 服务的留存日志中按 `fields.event:"problem_provisioning_failed"` 和题号找到出错步骤，再用同一 `fields.github_request_id` 查找 `github_response_failed`。后者记录 GitHub 操作、HTTP 状态、响应附带的限流和权限字段，以及可识别的错误原因。限流重置时间使用 Unix 秒。网络错误记录为 `github_request_failed`。

HTTP 状态异常的正文限读 8 KiB 和 250 毫秒。题仓 REST JSON 响应限读 16 MiB。GraphQL 响应沿用请求时限，写操作限读 8 KiB，证明查询限读 4 MiB。日志只记录识别出的原因，省略原始正文、凭据和 URL 查询字符串。GitHub 返回 HTTP 200 且正文包含 GraphQL 错误时，日志保留真实 HTTP 状态和 GraphQL 操作。

并行请求提前结束时，已经收到的异常响应以 `body_cancelled` 保存响应头。建仓后提交暂不可读的 409 以 `initial_commit_pending` 立即记录。账户绑定的失败可按 `exchangeUserToken` 和 `readAuthorizedUser` 查询。

### 部署判定的形式化验证

部署与凭据范围命令直接调用 Rust 的目标、镜像和副本判定函数。登记的检查使用严格 Verus 验证生产函数，并用 Rust 行为测试核对 HTTP、命令和故障恢复。

验证覆盖应用、项目、所有者、generation、明确的应用缺失响应、两个服务是否需要更新、就绪副本及其镜像摘要、发布后的 generation 回读，以及部署凭据是否只绑定目标服务和唯一匹配的操作。Rust 适配器提供 HTTP 字段、镜像字符串比较结果与服务列表。行为测试使用模拟响应核对这些输入。实际镜像来源、部署服务、集群观测、Rust 编译和 操作系统属于外部依赖。
