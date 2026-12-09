# 架构与数据

[English](architecture.md) · **简体中文**

沿请求路径了解网页与 API 如何配合，再为自己的应用选择写入确认、状态恢复和查询方式。

## 运行时架构

```text
Browser
|
+-- React / TypeScript
|   +-- HTTPS --> chrono-cd ingress (one origin)
|                 |
|                 +-- /     --> Web × 2 (Nginx) --> HTML / JS / CSS
|                 |
|                 +-- /api  --> Rust API × 3 (summer-web + Axum + Tokio)
|                               +-- Login and roles --> NyxID
|                               +-- Grants and discussions --> MongoDB
|                               +-- Signed proxy assertions
|                                   +-- ReplayGuard (Kameo, per process)
|                                       +-- EventStore --> MongoDB (default) or Redis Streams
|                                       +-- StateStore --> MongoDB (snapshots)
|
+-- Nyx Assistant SDK
    +-- Authorization --> NyxID
    +-- Voice call (microphone + playback) <-- WebRTC --> Voice provider
```

浏览器访问 `/` 加载网页，访问同一 HTTPS 源下的 `/api` 则由 Rust 服务处理。API 通过 NyxID 处理登录和组织角色，在 MongoDB 中保存 OAuth 授权和讨论。每通电话使用自己的麦克风轨道和 WebRTC 连接，挂断时在浏览器中释放两者。[部署路由](../infra/chrono-cd/README.zh.md#服务) · [身份与助手指南](identity.zh.md)

### 扩展 API

派生站点在 `web/src/main.tsx` 编排自己的导航与产品页。在应用根组件调用一次 `useAccountShell(page, locale, config)`，将返回的 `menu` 放入页头，在页面区域渲染 `content ?? hostPage`。共享模块持有浏览器账号会话，为 `account`、`admin` 和 `permission-guide` 提供标题与内容。宿主可继续使用同一会话渲染 `account/agent-activity` 等自己的子页面。

API 读取 `APP_CONFIG_PATH`（默认 `../app.config.json`）和部署环境，构建共享的 `Application`。Rust 入口将该实例登记到 summer-rs，通过 `WebPlugin` 装配 Axum 路由。公开接口 `GET /api/app` 用 `Component<App>` 取得共享配置。将新业务路由挂入现有路由树即可复用数据库和身份校验器。需要管理员分配授权的操作，同时登记到 `permissions::ACTIONS`。[服务装配](../api/src/main.rs) · [公开配置接口](../api/src/catalog.rs) · [组织操作](../api/src/permissions.rs)

应用监听 `PORT`（默认 3001）并运行装配好的路由。端口绑定失败会使进程以错误状态退出。派生应用的后台任务可与 HTTP 服务一同运行。受保护的业务操作通过 NyxID 核验身份，并读取 MongoDB 当前策略。策略相同时 Casbin 复用已编译的执行器，管理员的修改在下一次请求生效。

### 题仓发布和证明恢复

每个 Lean4Human API 副本绑定配置的 `PORT`，提供 summer-web 装配的路由。同一 Tokio 进程还处理待发布题仓和待处理证明。这三项工作共用启动时创建的应用，包括 MongoDB 连接、身份校验器、策略缓存和题仓初始化器。新增业务动作时在动作表登记，并在负责该资源的处理函数中鉴权。网页、Agent Key 和服务账号请求分别执行对应的 NyxID 和 Casbin 检查。[进程入口](../api/src/main.rs) · [业务动作与授权](../api/src/permissions.rs)

三个 API 副本共用托管 MongoDB 中的浏览器会话、OAuth 授权和待处理任务。证明回执用有期限的条件写入领取。论文清单按持久化游标推进，草稿写入中断后按唯一的原文条目和目标签名恢复。题仓发布完成时核对仓库、修订、运行和已存事件，成功后清除对应收件记录。后续请求或任务可以交给其他副本。[证明回执](../api/src/proofs.rs) · [论文交付](../api/src/papers/execution.rs) · [题仓发布恢复](../api/src/provisioning.rs)

核验者向任一 API 副本主动领单。副本从共享 MongoDB 读取派单 actor 的宿主与地址，将当前用户的命令送入同一个 Kameo 邮箱。邮箱合并同账号请求，对不同账号的候选席位作内存预留。最多四个读写 worker 并行查询资格、尝试签票并返回持久回执。未确定写入的请求保留原任务号和轮次版本。宿主用 MongoDB 的时间续租，签票时由数据库再核对租期与论文轮次版本。同一账号的唯一索引覆盖所有有效评审轮次。若宿主退出，后续请求在租约到期后可由另一副本接管，持票人仍能读回原任务号。API 副本之间需要能直连宿主公布的私有 TCP 地址。[派单与接管](../api/src/paper_dispatch.rs) · [资格、席位与报告](../api/src/papers/community.rs)

论文评审中，同一份原文的竞争清单共享一个建题决定。Kameo actor 按决定处理达额候选；提交共识时使用 chrono-kameo-es 的持久化优先模式。两个副本同时选中不同版本时，只有一个可以在该事件流的预期位置追加胜出记录。另一方重放该记录并返回同一个决定。后台执行器按已确认结果交付，题库用原有幂等键分配题号。[论文评审与题库职责](paper-inventories.zh.md)

### ReplayGuard

每个 API 进程按已配置的代理服务启动 ReplayGuard。同一签发方、受众和服务 ID 的三个 actor 打开同一条持久事件流。两个 actor 同时以相同版本追加事件时，chrono-kameo-es v0.5.1 会读取胜出的事件，在新状态上重新判断命令。同一份新断言只会有一个请求成功。重启的 actor 从共享快照和后续事件恢复。[actor 实现](../api/src/replay.rs) · [HTTP 与恢复测试](../api/tests/behavior.rs) · [订单示例](https://github.com/ChronoAIProject/chrono-kameo-es/blob/v0.5.1/examples/order.rs)

各副本合计最多记录 10,000 个未过期的断言编号，一个用户用三份新断言发起请求会占三条。进程重启时先读最近的快照，再重放后续事件。[断言恢复、快照与日志清理](../api/README.zh.md#断言状态恢复) · [身份指南](identity.zh.md)

### GitHub App 安装的额度与文件读取

题目发布、来源审核、手动恢复和证明核验都可能消耗同一安装的额度。每个 API 副本在发送安装请求前查询该安装与资源已确认的暂停时间。限流 actor 使用持久化优先的命令处理，先记录 GitHub 返回的截止时间，再让后续调用据此恢复。已在途的请求仍可能收到限流响应。写入结果未知时，发布流程沿用原有检查点核对 GitHub 上的实际状态。[订单示例](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1/examples/order_cluster) · [实现与验收](https://github.com/the-omega-institute/lean4human/issues/529)

固定提交的文件通过私网 Kameo 邮箱合并并发读取。MongoDB 按安装登记邮箱地址和租约，派单和文件邮箱共享同一进程监听器。邮箱按 App、安装、权限、题仓、提交和路径发放读取资格。取得资格的调用者用本地令牌请求 GitHub，检查返回路径、编码和大小后唤醒等待者。分支引用每次取当前值。成功字节保存在发起方的读取会话，邮箱只持有在途请求。宿主失联时，待确认的 GET 可以在租约过期后由新宿主重新受理。[文件读取](../api/src/provisioning/file_reads.rs) · [宿主接管](../api/src/file_routing.rs)

## 业务选型与自动扩容

先选**哪一步完成后可以向调用方返回成功**，再选事件存放位置和读侧索引。每行是一套可直接采用的组合。

| 业务场景 | 写入路径 | 成功时刻 | 崩溃恢复与一致性 | 查询路径 | 扩容单位 |
| --- | --- | --- | --- | --- | --- |
| 评论、账户设置、普通表单 | 直接条件更新 MongoDB | 数据库确认写入 | 按文档原子更新，按配置的写关注恢复 | MongoDB 复合索引 | 无状态 API 副本 |
| 临时房间、单局辅助状态 | `Entity::memory()` | 内存状态更新完成 | 重启清空；同一实体由单个进程处理 | actor 内存 | 按房间或会话分配所有者 |
| 单写者处理的有序更新 | `Entity::write_behind` 或 `Entity::write_behind_with_queue` + MongoDB 或 Redis 事件库 | 内存状态已更新，选定的队列已确认入队 | 各队列的恢复语义见下表，`flush()` 等待事件写入与消费确认 | 所有者内存或持久化投影 | 按独立业务流分片 |
| 订单状态、一次性断言 | `Entity::open` + MongoDB | 预期版本追加已持久化，内存已更新 | 跨副本版本竞争时重新求值，可从快照与尾部恢复 | 权威状态或 MongoDB 索引 | 独立订单、租户或服务流 |
| 有顺序要求且选用 Redis 日志 | `Entity::open` + Redis Streams | 预期版本追加并取得配置的刷盘确认，内存已更新 | 快照存 MongoDB；故障切换要提升含已确认写入的副本 | 权威状态或独立读模型 | 多流并行，同一流保持有序 |
| 可延迟的筛选、排序、分页 | 任一持久化事件组合 + `MongoProjection` | 写侧按所选模式确认，投影稍后可见 | 按版本更新查询文档，任务可重试和重建 | MongoDB 复合索引 | 独立读服务与投影消费者 |
| 分词、相关性排序、多维聚合 | 任一持久化事件组合 + `ElasticsearchProjection` | 写侧按所选模式确认，索引刷新后可搜索 | 外部版本阻止迟到任务覆盖新文档 | Elasticsearch 索引 | 搜索节点、索引分片和投影消费者 |

### 异步写回队列

每条异步写回流由一个写者负责。队列和 EventStore 独立选择，例如队列用 Redis Streams，事件用 MongoDB，快照也用 MongoDB。纯内存 actor 和持久化优先模式直接调用原有入口。模板的 ReplayGuard 要在多个副本之间确认断言只消费一次，因此使用持久化优先。

```text
Entity.execute
  |
  +--> WriteQueue [memory (default) | Redis Streams | Kafka]
         | local state applied + admission confirmed --> command returns success
         v
       FIFO worker --> EventStore [MongoDB | Redis Streams]
         |                |
         | durable append | idle snapshot --> StateStore [MongoDB]
         v
       acknowledge delivery (pop | XDEL | commit offset)
```

| 写回队列 | 命令何时返回成功 | 进程退出后怎样恢复 |
| --- | --- | --- |
| 有界内存（默认） | 内存状态已更新，事件已入队 | 从 EventStore 恢复已写入的前缀，内存中待写的事件会丢失。适合可重建的计数。 |
| Redis Streams | 内存状态已更新，入队的 XADD 已获主节点及配置副本的 AOF 刷盘确认 | 新写者读取同一专属 stream。事件库确认追加后才 XDEL。故障切换须提升含已确认写入的副本。 |
| Kafka（可选 feature） | 内存状态已更新，幂等生产者收到 `acks=all` 确认 | 每条流独占一个有序分区，新写者复用消费组。事件库确认追加后才提交 offset。按耐久性要求配置复制因子和最少同步副本，关闭日志压缩，保留期及容量须覆盖最长停机与积压。 |

三种 actor 模式共用 `execute`。异步写回在队列满时拒绝新命令，等待容量之外最多还有一条事件正在写入。重启时先恢复快照与日志，再依次核对并处理待确认事件，完成后才接新命令。切换队列前，停接新命令，等旧写者 `flush()` 成功并退出，再交接同一条流。若入队或追加结果未知，先用原队列恢复。

运行订单示例时，设定 `ORDER_WRITE_MODE=write_behind`，再通过 `WRITE_QUEUE_PROVIDER` 选择 `memory`（默认）、`redis` 或 `kafka`。Redis 和 Kafka 各用自己的连接配置。选用 Kafka 时开启同名 Cargo feature。[连接配置和运行示例](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1#执行一条命令)

### 讨论写入与断言判重

**普通读写用 MongoDB。** 讨论、评论和 OAuth 授权只需要当前状态。模板直接按文档检查权限。发布回复时，MongoDB 确认条件更新命中目标话题后，API 才返回 HTTP 201。API 重启后，下一次请求仍从同一 MongoDB 集合读取话题和回复。流量增加时，负载均衡可把请求分给多个 API 副本，同时要核对查询计划、连接数和数据库容量。[讨论空间与存储](../api/README.zh.md#讨论空间)

**需要命令顺序或历史恢复时用 Kameo 事件溯源。** ReplayGuard 记录已经消费的一次性断言。订单系统可以每个订单一条流，不同订单交给不同 worker 并行处理。同一条热点流的写入仍要串行。模板的 ReplayGuard 按签发方、受众和服务共享流，单纯增加 API 副本无法提高这条流的写入上限。

### 发布命题账本

首页和故事页需要向所有访客展示同一份统计，无人访问时也要每十分钟更新。MongoDB 的 `catalogSnapshots` 集合在 `_id: "overview"` 的文档中保存最近一次发布结果。每个 API 副本处理 `GET /api/v1/problems/overview` 时，按主键读取一次 `published` 字段，返回公开命题总数、待证数、已证数、已否证数、去重的已铭刻发现者人数，以及这次成功读取源数据的开始时间。[题库规格](../spec/catalog.zh.md)

1. 各 API 副本在启动和每个 UTC 整十分钟边界尝试认领当前窗口。MongoDB 通过同一文档的条件更新授予一份短租约。只有持有者读取已公开命题和核验回执，分类计数，按 GitHub 数字 ID 去重发现者，并校验三类题数之和等于总数。
2. 持有者用窗口和认领标识作条件，一次写入五项计数和 `updatedAt`。正常窗口只执行一次源聚合。持有者失败后，另一次尝试可在租约到期时接手同一窗口。中断的计算可能重做，每个窗口最多成功发布一次。已失去认领权的旧任务无法覆盖新结果。
3. 刷新进行中或失败时，请求仍返回上一份完整结果及原始时间。还没有已发布结果，或 MongoDB 无法提供这次点读时，接口返回 HTTP 503。源数据聚合成功且题库为空时，发布五个零值。

三个 API 副本已有定时调度和数据库访问能力。共同认领一个窗口可避免每个副本独立计算、各自保存备份时的三次全量聚合和读数差异。独立 worker 会增加一个部署服务，需要调整发布凭据并处理滚动更新时新旧 worker 的交接。增量计数还要处理既有回执的变化，以及某位发现者最后一条有效铭刻被更正的情况。每十分钟一次的时效要求允许直接从源数据重算。[部署清单](../infra/chrono-cd/release.mjs) · [发布凭据作用域](../infra/chrono-cd/scope.mjs)

滚动发布期间，旧版副本继续提供各自的内存结果。新版副本启动时尝试发布，共享第一份成功结果。两个版本的公开响应字段相同。发布后用请求标识定位每个就绪 API 副本，在同一窗口核对计数与 `updatedAt`，再核对下一窗口由后台发布的新时间。回滚到旧版镜像会恢复其各副本独立取数的行为。MongoDB 可保留这条派生记录供再次升级使用。[物化视图路线图 #428](https://github.com/the-omega-institute/lean4human/issues/428)

### 贡献者排行榜与公开聚合快照 Actor

贡献者排行榜、标签与学科目录、热门命题各由常驻 actor 在每个 API 副本维护内存快照。它们在启动和 UTC 整十分钟边界刷新，无人访问时照常更新。刷新失败后保留上一次成功快照。首次成功前，对应接口返回 HTTP 503。[周期快照实现](../api/src/snapshots.rs)

| Kameo actor | 接口 | HTTP 读取是否查询 MongoDB | 刷新策略 |
| --- | --- | --- | --- |
| `ContributorBoard` | `GET /api/v1/leaderboard` | 否（纯内存快照，带 `updatedAt`） | 启动、首解或元数据更新、UTC 每 10 分钟 |
| `CatalogTaxonomyBoard` | `GET /api/v1/problems/tags`、`GET /api/v1/problems/subjects` | 否（纯内存完成选中置顶、别名过滤、排序与 100 项截断） | 启动 + UTC 每 10 分钟 |
| `HotProblemsBoard` | `GET /api/v1/problems/hot` | 匿名请求否；已登录请求对当前入选的 ≤20 道题使用投票复合索引，一次聚合读回最新票数和本人的 `voted` | 启动 + UTC 每 10 分钟；`PUT /vote` 新增票后通过内存 `RecordVote` 即时更新排序，发现已结题时内存移除 |

投票或结题先更新处理请求的副本。其他副本在下一个成功的 UTC 整十分钟快照中更新匿名榜和入榜题目。登录用户读取当前入榜题目时，即使请求落在其他副本，也会得到 MongoDB 中的票数；题目详情同样读取持久化投票。

每道已发布的题目最多贡献一分。门户核对题仓受保护 main 的第一父提交历史、原 PR 作者和当前目标的证明或否证回执，把首解的回执 ID 与合入提交固定在题目上。题目详情用这份记录展示作者、PR 和合入提交。匿名接口 `GET /api/v1/leaderboard` 按这份记录的 GitHub 数字 ID 汇总题数，并依原文表述标签给首解分类。每份十分钟快照从全部贡献者中分别选出原文已证（`formalizations`）和猜想或开放问题（`openResolutions`）的正分前 100 人。页面读取同一快照中的两份榜单。v1 响应同时保留原有的总榜字段 `entries`。通过验证的后续解答仍可在个人贡献和题目验证历史中查看。[计分规格](../spec/catalog.zh.md#按被接纳的首解题数比较贡献者)

`proofProblems` 与 `proofRecords` 保存首解事实。应用用 chrono-kameo-es v0.5.1 的 `MongoProjection` 按题号写入可重建的平面集合 `honorsAcceptedSolutions`。启动后在后台创建索引并回填，核对首解或编辑已就绪命题时更新一题。失效条目移除首解字段并保留修订号，避免迟到写入恢复旧首解。Actor 优先读取经过多数读时间戳确认的投影，时间戳变化或不可取得时用两张源表的平面查询重新核验。

榜单的 HTTP 与 WebSocket 共用 Actor 已序列化的内存结果。贡献者档案用覆盖索引检查时间戳，只为当页读取文献详情。个人荣耀在证明和论文查询结束后再核对 GitHub 绑定。命题账本保留 `catalogSnapshots` 单发布者租约，在 Rust 里对平面结果计数。HTTP 监听及健康检查与索引和回填独立运行。

### 哪些页面订阅 WebSocket

| 页面和数据 | 更新如何到达浏览器 | 可见性与一致性 |
| --- | --- | --- |
| 贡献榜 | `/api/v1/leaderboard/live` 推送最近成功的完整榜单，以及 actor 此后发布的榜单。 | 数据公开；两份分类榜共用一次计算和时间。 |
| 首页、故事页的命题账本 | `/api/v1/problems/overview/live` 推送 MongoDB 已发布的完整统计。 | 胜出的租约持有者发布，每个副本向本地连接转发已确认的结果。 |
| 首页热门待证题 | `/api/v1/problems/hot/live` 发出更新通知，页面用当前语言及账号重读 `GET /api/v1/problems/hot`。 | 通知只表示榜单可能已变。标题、票数和本人的 `voted` 由原查询提供。其他副本按已有刷新窗口追上。 |
| 标签、学科筛选和题库分页 | 打开或更改筛选时读取 HTTP。 | 结果依赖语言、所选项及游标，后台刷新可供下一次查询使用。 |
| 论文轮次与执行、讨论、个人贡献和服务授权 | 页面按操作和身份读取 HTTP。 | 论文工作者会更新持久状态，详情按读者权限呈现；私有讨论和授权在读取时核对当前主体。 |
| 断言去重、仓库供应和论文任务分配 actor | 后台完成工作，通过对应业务对象查询结果。 | 内部消息供执行者使用，其中包含租约、身份或任务数据。 |

快照适合允许跳过中间版本的页面。连接恢复时重新取得当前值，更新失败时保留上次成功的数据及时间；浏览器在实时链路不可用时可以走原 HTTP 读路径。订阅数量不会改变后台生成快照的频率。[产品验收](../spec/catalog.zh.md) · [项目路线图 #453](https://github.com/the-omega-institute/lean4human/issues/453)


### 游标分页与索引

模板用 summer 0.7.2 和 summer-web 0.7.3 装配 Axum API，由 MongoDB Rust 驱动 3.10.2 执行讨论查询并创建索引。使用 MySQL、PostgreSQL 或 SQLite 的 SQL 应用可采用 Summer SeaORM 插件的 `PaginationExt::page`。它接收页码和页长，先统计符合条件的总行数，再用 SQL `LIMIT` 和 `OFFSET` 读取指定页。MongoDB 讨论列表用本页最后一个可见话题的 ID 响应网页的“加载更多”。[模板依赖](../api/Cargo.lock) · [Summer WebPlugin](https://docs.rs/summer-web/0.7.3/summer_web/struct.WebPlugin.html) · [Summer SQL 分页](https://github.com/summer-rs/summer-rs/blob/018aeee8c9b483a0f4851f14e9761c876cb544cc/summer-sea-orm/src/pagination.rs#L254) · [SeaORM 查询](https://github.com/SeaQL/sea-orm/blob/2.0.0-rc.38/src/executor/paginator.rs#L45)

公开话题按 `visibility: "public"` 筛选，以唯一且不可变的 `_id` 降序排列，最多读取 21 条。每页展示 20 条，读到第 21 条时，API 将第 20 条的 ID 作为 `nextCursor` 返回。下一次请求将它作为 `before`，沿用同一空间和筛选条件，增加 `_id < ObjectId(before)`。符合条件的记录不超过 20 条时，游标为 null。如果派生应用按可能有重复值的字段排序，再加一个稳定且唯一的字段区分同值记录，把两者都写入游标、范围条件和索引。[话题查询](../api/src/discussions.rs) · [分页边界](../api/src/pagination.rs) · [MongoDB 范围分页](https://github.com/mongodb/docs/blob/8240438911cf7b2a75f7609fb9a9f21c0034b05d/source/reference/method/cursor.skip.txt#L113)

公开话题的 `public_feed` 索引按 `{visibility: 1, _id: -1}` 排列。个人和组织话题使用 `owner_feed`，键为 `{ownerType: 1, ownerId: 1, _id: -1}`。两种查询都先按前导字段等值筛选，MongoDB 可以定位到游标，再沿索引顺序读取后续记录。[索引定义](../api/src/store.rs) · [MongoDB 复合索引字段顺序](https://github.com/mongodb/docs/blob/8240438911cf7b2a75f7609fb9a9f21c0034b05d/source/tutorial/equality-sort-range-guideline.txt)

从有代表性的一组公开话题中，取靠后某页返回的游标字符串，在 mongosh 中赋给 `before`，运行下列深页查询。测量首页时省略 `_id` 条件。两次使用同一批数据、筛选、投影和条数上限。

```javascript
db.discussionThreads.find(
  { visibility: "public", _id: { $lt: ObjectId(before) } },
  { comments: 0, body: 0 }
).sort({ _id: -1 }).limit(21).explain("executionStats")
```

在获选计划中查看 `IXSCAN` 使用的索引是否为 `public_feed`，以及是否出现单独的 `SORT` 阶段。这个索引本身就能提供所需顺序。对仍有后续记录的满页，把 `totalKeysExamined`、`totalDocsExamined` 与查询返回的 21 条记录比较。首页和深页扫描数都接近 21，表明数据库能直接定位到该页。增加筛选条件可能需要检查更多候选记录。如果列表通过聚合判断哪些记录可见，测量完整管道，把条数限制之前的关联查询与筛选也计入。[MongoDB 执行统计](https://github.com/mongodb/docs/blob/8240438911cf7b2a75f7609fb9a9f21c0034b05d/source/reference/explain-results.txt)

### 查询投影与自动扩容

**读写分离时按查询选择投影。** 投影 worker 按流 ID 从快照和后续事件恢复状态，再写入带版本的查询文档。按状态筛选、排序、游标分页可用 MongoDB 投影及复合索引。分词、相关性排序和搜索聚合可用 Elasticsearch。两种实现都能重试并防止旧版本覆盖新版本。业务队列负责投递、重试及遗漏流的对账。权限和要求立即看到刚提交写入的判断，直接读取权威状态。[投影实现和示例](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1#构建查询投影)

**自动扩缩容由部署平台执行。** Kubernetes 配置了资源请求和 Metrics API 后，可以用 HPA 按 CPU 扩缩 API 副本。投影 worker 可以按队列积压量或最旧任务等待时间扩缩。副本上限要计入数据库连接预算。模板当前所在的 chrono-cd 租户环境使用固定副本数。平台内部环境支持 `autoscaling: {min_replicas, max_replicas, cpu_utilization}`。本项目尚未测量生产吞吐或自动扩容阈值。[Kubernetes Pod 水平自动扩缩容](https://kubernetes.io/zh-cn/docs/concepts/workloads/autoscaling/horizontal-pod-autoscale/)

存储、快照及两种投影实现都在独立 Rust 库中。模板显式编写业务命令、事件和状态转换。[独立库和可运行的 Kameo 订单示例](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1)
