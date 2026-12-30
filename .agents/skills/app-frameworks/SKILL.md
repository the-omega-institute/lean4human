---
name: app-frameworks
description: Lean4Human 主站开发、证明模板变更和跨仓交付时使用。按需求拆分 Issue，设计架构，确定专用 staging 模板验收与生产 PR 的顺序。应用选型涵盖 chrono-kameo-es、MongoDB、Redis 和 Kameo actor。
---

# Lean4Human 开发与交付

先沿实际入口找到负责仓。**改证明模板时，先在专用 staging 模板仓开发、合入并用新题仓验收。通过后才向生产模板推送改动、开 PR 或推进已有 PR。** GitHub Generate 只能复制模板默认分支，生产仓的草稿或测试分支无法供 staging 门户选用。

## 从问题倒推交付

1. **需求与审计。** 写明谁从哪个入口遇到问题、最小反例、预期结果及范围。对照当前 SPEC、实际调用方和固定版本追到产生差异的位置。区分主站、题仓模板、上游工具与单题内容。模板变更默认只作用于以后创建的题仓，存量题仓写入或迁移另定范围。
2. **路线图。** 在负责仓复用或创建 Issue。从最终用户能核验的结果倒推设计、实现、采用与验收。复杂或跨仓任务用父路线图和原生子 Issue，画出各方交接、失败分支与先后次序。只把真实前提登记为阻塞。每个验收结果各写一条 `- [ ]`，列明输入、通过条件和证据出处。要求专业外部技能时，在每个 Issue 和每项验收旁关联所用技能的固定版本。
3. **架构与设计。** 画出触发者、写者、权威数据、派生数据和读者。比较现有路径与替代方案，明确接口、权限、隔离键、回执、并发、时效、故障恢复和回退条件。按实际规模估算存储、外部调用和延迟。确认上游缺陷后在负责上游修复和验证，下游核对实际采用的版本与行为。
4. **实现与本地验收。** 从负责仓最新目标分支固定基线，单项改动走 `feature/`，涉及规则、稳定性或联合验收走 `integration/`。先复现失败，再改实际入口和受影响的登记、测试及说明。按变更范围跑登记检查，覆盖正常、拒绝、重复和中断恢复。复杂变更先固定样本、并发、故障点、时间窗和阈值，合入前完成适用的压力、故障和性能测试，记录命令、版本、观测值与退出状态。[本地与预发布验收](../../../docs/deployment.zh.md#从需求到预发布)

## 主站与客户端

- 主站 `the-omega-institute/lean4human` 通过 PR 合入 `dev`。集成分支推送只检查。核对实际合入提交及落地检查。触发部署时核对同版 `Publish Nyx app` 的路由、就绪副本、镜像摘要和 `staging-verified`，再按 Issue 实测 staging 业务。仅改本库技能时，核对合入文件和调用场景，按实际发布选择判断是否有部署。
- 主站普通开发到适用的 staging 验收通过为止。生产发布单独发起，整批从已验收的 dev 快照冻结 `release/current`，单发从当前 `main` 切 `hotfix/<事项>`，按发布流程验证后向 `main` 提 PR。配套的 `the-omega-institute/lean4human-agent-skills` 也在自己的 `dev` 开发、验收，正式发布前先核对主站实际兼容性。[发布与恢复](../../../docs/deployment.zh.md#合并后自动部署)

## 证明模板的开发顺序

两份模板都以 `main` 供门户建仓。改动涉及受保护文件或契约时，先核对用户对具体差异的显式授权。按仓、PR 和提交分别核验授权。需要主站识别新输入时，先让对应环境的主站兼容旧题与新输入。核实已获准发布的生产主站版本实际兼容后，才进入第 4 步，包括开生产模板草稿 PR。[模板契约与发布顺序](../../../spec/template-contract.zh.md#授权和发布顺序)

```text
[预发布模板 main] -- 门户 Generate --> [lean4human-staging 新题仓]
    |                                     +-- 缺证或失败 --> 原题查证、补验
    |                                     +-- 通过且交付到生产 --> 对比差异
    |                                                              |
    +<-- 影响验收时重新验证 ----------------------------------------+
                                                                   +-- 已覆盖
                                                                         |
                                            [生产模板 PR] <--------------+
                                                 +-- 合入 main --> 核对新仓
```

1. **先改预发布模板。** 在 [the-omega-institute/lean4human-prover-template-staging](https://github.com/the-omega-institute/lean4human-prover-template-staging) 从 `main` 开发并向该仓 `main` 提 PR。固定 base、head 和受检树，核对该仓必需检查及 `Template contract authorization`。合入后回读真实 SHA、根树和落地运行。已有提前创建的生产 PR 保持草稿并暂停自动合并。
2. **从 staging 门户实际建仓。** 按[站点参与技能](../chrono-app-participate/SKILL.md)核对站点、连接和主体。通过预发布门户创建标明用途的独立验收题。核对模板 ID `1494331159` 和 App 身份。分别记录模板来源提交与 `lean4human-staging` 新仓的初始提交，比较两者的根树。首次写入 `problem.json` 的唯一父提交应为新仓初始提交。结果不明时沿原请求和题号查证，避免重复建仓。
3. **核对用户结果。** 沿生成原稿、独立来源审核、准入产物和门户 `ready` 核对。验证证明流程时先确认错误或缺证会被拒绝且没有有效回执，再用有效投稿核对同一仓、PR、提交、运行和尝试的计划、内核日志、证明回执、合并结果及门户读回。涉及 Pages 时核对部署提交和可访问页面。涉及定时触发时，在 Issue 预先指定观察环境和时间窗，核对 Actions 与 webhook，用正常投递作对照。缺证、取消、超时或失败均暂停晋级，保留原始坐标并在修复后核对同次完整产物。[题仓验收原件](../../../spec/template-contract.zh.md#固定输入与证据)
4. **通过后再推进生产模板。** 交付范围包含生产模板时，从 [the-omega-institute/lean4human-prover-template](https://github.com/the-omega-institute/lean4human-prover-template) 的 `main` 移植已验收差异。逐项比对改动文件、触发条件、受保护输入和依赖，说明环境差异，避免整树覆盖。影响验收结论的差异先回预发布补验。生产 PR 附 staging 合入提交、新题、运行及回执链接，在该仓固定候选上重新核对必需检查再合入。
5. **核对实际采用。** 回读生产模板 `main` 合入树、首次推送与适用的发布结果。需验证建仓时，优先只读核对随后自然创建的 `lean4human` 新仓、模板 ID `1479728351`、初始树和业务事件。完成 Issue 指定的观察窗。出现回归时先阻止新仓继续采用异常版本，按原授权经预发布验证回退到已知兼容组合，保留已建仓的版本支持。

## Staging 验收、可选凭证复用与自动收尾

逐项附原始证据并勾选。每个子 Issue 满足全部条件后立即以 `completed` 关闭并回读，父路线图还须核对跨仓采用结果。待验项保持开放，写明缺口、责任方和恢复条件。验收期间换版时，按实际版本补验受影响的结果。

staging 验收仅在条件涉及登录态、多账号协作或 GitHub 操作时按需登录或复用已有登录。可匿名验证的路径直接验收。本机没有 Docker 或验收用不到 Docker 时，无需安装或启动。本机、Docker 容器及本地资源清单中已保存或登记的 staging 凭证均已预授权，包括 `nyxid` 连接、`gh` 登录和持久 Chromium 会话（`chromium-profile` 或 `storage-state.json`）。验收需要时直接复用，无需再向用户请示。需要查找凭证时，可从 `git rev-parse --path-format=absolute --git-common-dir` 返回的目录下查看 `lean4human/local-resources.md` 或该文件同目录的 `staging-credentials/`（如有）。测试浏览器登出时使用单独授权的临时 OAuth 会话，避免吊销持久主会话的服务端授权。

## 应用架构选型

业务组件选型前，从宿主的 `api/Cargo.lock` 和 `web/package-lock.json` 核对版本。按下表清点锁定版本的完整 DEMO。沿入口读到命令处理、写入、查询及故障断言。在设计 Issue 记录固定源码与验收出处、适用的业务操作和关键差异。对其余示例简述不适用的原因。升级依赖时重新从示例入口枚举子命令。

Lean4Human 生产环境已启用 Redis。本仓首次创建只申请 MongoDB，[上游模板](https://github.com/ChronoAIProject/chrono-app-template/blob/ff8e36b553d778c9b453ae45900893afcb10f306/infra/chrono-cd/src/release.rs)新建应用默认申请 MongoDB 和 Redis。升级沿用原绑定。先看[本站业务写入与恢复路径](../../../docs/architecture.zh.md#business-design)。

## 按成功回执选择运行方式

由 [Cargo 清单](../../../api/Cargo.toml) 和[锁文件](../../../api/Cargo.lock)定位 [chrono-app-runtime v0.1.3](https://github.com/ChronoAIProject/chrono-app-runtime/tree/52d947849e89f43cd702556e1184dd4afe92a28c)。按[六种调用的对照表](../../../docs/architecture.zh.md#运行库的使用边界)核对触发方、隔离键、回执和恢复证据。

1. 只有请求到来才读的验签公钥用 [Keys::key_set](../../../api/src/identity.rs) 的 OnDemandRefresh。按实例合并加载，沿用主站时效和冷却判断。用已知密钥 299/300 秒、未知密钥与重试 4/5 秒及取消后的实际结果验收。主体、受众、委托和一次性领取仍走原入口。
2. 无人访问也要计算时，先对照主站 [PeriodicSnapshot](../../../api/src/snapshots.rs) 的安装回调、变更合并、共享发布和停止行为。贡献榜、分类、热门题和科研机构的更新来源不同，保留各自的读者和冷启动失败处理。
3. 已提交的命令按原键找回日志版本。可靠入队只说明已受理。独占发布要在写端检查所有权。外部操作失联按原台账查证。本站用 chrono-kameo-es v0.7.0 执行持久命令，沿用原有统计协调和 Zenodo 恢复路径，不启用运行库的可选特性。
4. [服务入口](../../../api/src/main.rs)先绑定，再装配 Summer 和 Axum。分别检查组件能否取回、业务任务是否启动及读者能否收到响应。用[真实监听和失败用例](../../../api/tests/http.rs)核对构建失败收回、首次停止信号与迟到升级。

## 逐项分析 chrono-kameo-es 的 DEMO

先从宿主 `api/Cargo.lock` 确认实际提交。下列入口属于 v0.7.0 的 `9102cd16`。在该依赖仓检出这个提交，按 README 的前置条件运行需要复现的入口。例如 `cargo run --locked --example order_cluster -- tournament` 需要专用 MongoDB 数据库，`realtime` 还需要 Redis。将上游断言和宿主实测分开记录。[订单分派](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order.rs) · [集群子命令](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order_cluster.rs) · [运行条件](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/README.md)

| 演练 | 设计要回答的问题 | 可核对的回执与故障边界 |
| --- | --- | --- |
| `order` 的默认入口、`ship`、`project`、`reconcile` | 状态属于进程、事件流还是查询文档？ | 默认三个进程各接受版本 1。具名订单按 ID 分派。持久化优先等待事件追加，异步写回的入队和最终写入有时间差，示例发货等到 `flush`。投影按版本补建。[执行与对账](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order.rs) |
| `order` 的 `enqueue`、`submit`、`consume`、`project-next`、`get` | 要确认入队、业务提交，还是指定版本已可查询？ | 入队只返回消息 ID。提交后发送通知，投影写入后确认通知。指定最低版本查询区分缺失、落后和就绪。本站用 MongoDB 直接确认提交，无需新增消费组。[处理入口](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order/cqrs.rs) · [中断与重投](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order/cqrs_tests.rs) |
| `order_cluster` 默认三节点和单节点入口 `NODE LISTEN_MULTIADDR [SEED_MULTIADDR ...]` | 同时发货或宿主退出后，谁能确认成功？ | 同一订单只接受一次。退出宿主、更新幸存节点的成员表后再读，仍为版本 1。应用负责成员变更。[故障演练](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order_cluster/demo.rs) |
| `leaderboard` | 正式赛果与可重建排名如何衔接？ | 同结果 ID 重投不重复加分，载荷冲突被拒。若追加成功后投影中断，可重投原结果或按赛季重建。[计分与排名](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order_cluster/leaderboard.rs) |
| `tournament` | 同一页面的五种操作各需什么保证？ | 名额用 MongoDB 条件更新，当前赛季留在终端，正式计分用持久事件，排名查贡献投影，浏览计数允许内存排队。用旧版本改名额会冲突，`flush-views` 后其他节点可读已确认计数。[赛事合同](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/docs/storage-contracts.md#赛事公开榜) |
| `realtime` | 哪些信息只对在线者或租期内有效？ | Pub/Sub 至多一次，离线提示会错过。同一会话在两节点续心跳仍计一人，到期移出。正式赛果可从 MongoDB 查回。[三节点收发和过期断言](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/examples/order_cluster/live_demo.rs) |
| `bench` | 热点在首次写、重复写还是 Top N 读取？ | 用同一并发度、新赛季和专用库比较三阶段吞吐、P95 与最终积分。上游回环网络的测量仅作复现基准。[压测方法和测量窗口](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/docs/cluster-benchmarks.md) |

**本版观赛示例覆盖七种存储组合。**本地选赛季用内存，场务最近状态用 Redis（120 秒），榜单名额用 MongoDB。跨设备书签用内存与 Redis（保存后 24 小时），具名订单用内存与 MongoDB。已知场次的赛果卡用 Redis 与 MongoDB，命中续期 60 秒，失联可回源。完整 `card` 命令还从本地 actor 取赛季。关注清单最多五场，最近一次添加后保留 24 小时。这些是示例的业务期限。采用前核对本次操作的访问范围、允许丢失的数据、到期起点与回源成本。[七种组合与九种事件写入配置](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/README.md#按业务数据所在位置选组合) · [换设备、冷读、热读及失联](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/docs/realtime-audience.md) · [订单的重启和重建验收](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/docs/order-acceptance.md)

Redis 的用途由所需回执决定。临时状态用带到期时间的键，在线通知用 Pub/Sub，可重建内容用有权威回源的缓存。将 Redis Streams 用于事件库或写回队列需要单独核对 AOF、刷盘副本与故障切换，快照仍在 MongoDB。选择写回时还要给每条流分配单写者。[存储与队列合同](https://github.com/ChronoAIProject/chrono-kameo-es/blob/9102cd16f0f6a793662aabfd758453daec76dc47/README.md)

## 框架接入位置

| 产品需要 | 接入位置与职责 |
| --- | --- |
| 网页交互与展示 | 在 `web/src/` 的 React 页面读取 HTTP API。TypeScript 描述响应与页面状态，Vite 负责开发服务和生产打包。页面刷新计时器随页面卸载清理。 |
| HTTP 或共享服务 | 在 `api/src/main.rs` 将业务 Axum 路由挂到现有路由树。Summer 通过 `add_component` 登记共享实例，`summer-web` 装配路由。沿用现有身份校验、HTTP 状态和 OpenAPI 登记。 |
| 页面需要及时收到 actor 的计算结果 | 参考 `api/src/snapshots.rs` 和贡献榜。通过现有 Summer/Axum 路由升级 WebSocket，actor 用 Tokio `watch` 发布最近完整快照。重连先取当前值，离页释放订阅。 |
| 查询与保存 | 从共享 `Application` 复用 MongoDB 连接。列表和统计在数据库里过滤、聚合和排序。讨论区展示了直接读写文档和有索引的分页。 |
| 命令需要串行、状态有唯一写者 | 用 Kameo actor 接收业务消息。调用者需要确认计算已完成时等待消息回复。本站的 `api/src/paper_dispatch.rs` 展示了 actor 的接入；业务需要持久历史与重放时再用事件存储。 |
| 自有状态按时刷新 | 常驻 actor 持有快照、时钟和刷新规则，用一次延时自消息预约下一次工作。HTTP 向该 actor 读取快照。 |
| 独立业务日程 | 需要独立于某个 actor 的定时作业时，可用 Summer 装配 `summer-job`，由服务进程管理其生命周期。 |

数据恢复、MongoDB 索引和 Elasticsearch 全文检索的适用范围见模板架构指南。[架构与数据](../../../docs/architecture.zh.md)

## 每十分钟更新一次的服务端榜单

1. **启动。** 在服务启动时创建常驻 Kameo actor，交给它 MongoDB 读入口、时钟和业务刷新间隔。actor 在启动时给自己发第一条无参数 `Refresh`。Axum GET 通过读消息获取 actor 持有的最近成功快照和时间。明确冷启动时尚无快照的响应。
2. **刷新。** actor 处理 `Refresh` 时读取自己的时钟，按 UTC 十分钟窗口判断是否到期。到期时聚合数据，成功后一起替换快照和时间。失败时保留上一次成功结果。完成本次处理后，根据当前时间计算下一个边界，再预约一条延时自消息；这样计算耗时不会累积成刷新偏移。Kameo 0.22.2 的 `actor_ref.tell(Refresh).send_after(delay)` 返回可管理的任务句柄。actor 保持一个待发的预约，关闭时取消和收取该任务，等待已受理的工作结束。
3. **验收。** 用可控时钟验证启动、窗口内重复消息、跨界更新、失败后的下一次恢复及关闭。运行生产入口时，关闭页面，在相邻窗口之间更改输入，整个窗口保持无人访问。用后台完成记录核对发布时间；此后首次 GET 应看到已经完成的更新。每个 API 副本各有自己的 actor。业务确实要求跨副本一致或全站唯一执行时，再设计共享快照或写入协调。

## 有独立业务日程时接入 Summer

模板用 Summer 0.7.2 的 `build()` 装配组件，通过 `summer_web::finalize_router` 取得路由，由 `main` 调用 `axum::serve`。这条路径将调度器的启动和停止交给 `main`。`AppBuilder::run()` 会执行已登记的 scheduler 回调，适合由 Summer 管理整个服务的应用。[Summer 生命周期](https://docs.rs/summer/0.7.2/summer/app/struct.AppBuilder.html) · [WebPlugin](https://docs.rs/summer-web/0.7.3/summer_web/struct.WebPlugin.html)

保留模板的 Axum 监听方式时，在同一 Summer builder 登记 `summer_job::JobPlugin`，构建后通过 `get_expect_component::<summer_job::JobScheduler>()` 取得调度器。使用 `add(job).await` 登记独立作业并调用 `start().await`，服务关闭时调用 `shutdown().await` 并等待已受理的工作。若作业需要唤醒 actor，回调只投递事件，actor 根据自己的时钟和状态决定是否刷新。按产品要求选择时区，`summer-job` 0.7.1 的 `Job::cron` 使用本地时区，`tokio-cron-scheduler` 0.15.1 的 `Job::new_async` 使用 UTC。[JobPlugin](https://docs.rs/summer-job/0.7.1/summer_job/struct.JobPlugin.html) · [异步 cron 任务](https://docs.rs/crate/tokio-cron-scheduler/0.15.1/source/src/job/mod.rs)
