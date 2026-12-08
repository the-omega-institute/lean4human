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

API 读取 `APP_CONFIG_PATH`（默认 `../app.config.json`）和部署环境，构建共享的 `Application`。Rust 入口将该实例登记到 summer-rs，通过 `WebPlugin` 装配 Axum 路由。公开接口 `GET /api/app` 用 `Component<App>` 取得共享配置。将新业务路由挂入现有路由树即可复用数据库和身份校验器。需要管理员分配授权的操作，同时登记到 `permissions::ACTIONS`。[服务装配](../api/src/main.rs) · [公开配置接口](../api/src/catalog.rs) · [组织操作](../api/src/permissions.rs)

应用监听 `PORT`（默认 3001）并运行装配好的路由。端口绑定失败会使进程以错误状态退出。派生应用的后台任务可与 HTTP 服务一同运行。受保护的业务操作通过 NyxID 核验身份，并读取 MongoDB 当前策略。策略相同时 Casbin 复用已编译的执行器，管理员的修改在下一次请求生效。

### 题仓发布和证明恢复

每个 Lean4Human API 副本绑定配置的 `PORT`，提供 summer-web 装配的路由。同一 Tokio 进程还处理待发布题仓和待处理证明。这三项工作共用启动时创建的应用，包括 MongoDB 连接、身份校验器、策略缓存和题仓初始化器。新增业务动作时在动作表登记，并在负责该资源的处理函数中鉴权。网页、Agent Key 和服务账号请求分别执行对应的 NyxID 和 Casbin 检查。[进程入口](../api/src/main.rs) · [业务动作与授权](../api/src/permissions.rs)

三个 API 副本共用托管 MongoDB 中的浏览器会话、OAuth 授权和待处理任务。证明回执用有期限的条件写入领取。论文清单按持久化游标推进，草稿写入中断后按唯一的原文条目和目标签名恢复。题仓发布完成时核对仓库、修订、运行和已存事件，成功后清除对应收件记录。后续请求或任务可以交给其他副本。[证明回执](../api/src/proofs.rs) · [论文交付](../api/src/papers/execution.rs) · [题仓发布恢复](../api/src/provisioning.rs)

论文评审中，同一份原文的竞争清单共享一个建题决定。Kameo actor 按决定处理达额候选；提交共识时使用 chrono-kameo-es 的持久化优先模式。两个副本同时选中不同版本时，只有一个可以在该事件流的预期位置追加胜出记录。另一方重放该记录并返回同一个决定。后台执行器按已确认结果交付，题库用原有幂等键分配题号。[论文评审与题库职责](paper-inventories.zh.md)

### ReplayGuard

每个 API 进程按已配置的代理服务启动 ReplayGuard。同一签发方、受众和服务 ID 的三个 actor 打开同一条持久事件流。两个 actor 同时以相同版本追加事件时，chrono-kameo-es v0.4.3 会读取胜出的事件，在新状态上重新判断命令。同一份新断言只会有一个请求成功。重启的 actor 从共享快照和后续事件恢复。[actor 实现](../api/src/replay.rs) · [HTTP 与恢复测试](../api/tests/behavior.rs)

各副本合计最多记录 10,000 个未过期的断言编号，一个用户用三份新断言发起请求会占三条。进程重启时先读最近的快照，再重放后续事件。[断言恢复、快照与日志清理](../api/README.zh.md#断言状态恢复) · [身份指南](identity.zh.md)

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

运行订单示例时，设定 `ORDER_WRITE_MODE=write_behind`，再通过 `WRITE_QUEUE_PROVIDER` 选择 `memory`（默认）、`redis` 或 `kafka`。Redis 和 Kafka 各用自己的连接配置。选用 Kafka 时开启同名 Cargo feature。[连接配置和运行示例](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.4.3#执行一条命令)

### 讨论写入与断言判重

**普通读写用 MongoDB。** 讨论、评论和 OAuth 授权只需要当前状态。模板直接按文档检查权限。发布回复时，MongoDB 确认条件更新命中目标话题后，API 才返回 HTTP 201。API 重启后，下一次请求仍从同一 MongoDB 集合读取话题和回复。流量增加时，负载均衡可把请求分给多个 API 副本，同时要核对查询计划、连接数和数据库容量。[讨论空间与存储](../api/README.zh.md#讨论空间)

**需要命令顺序或历史恢复时用 Kameo 事件溯源。** ReplayGuard 记录已经消费的一次性断言。订单系统可以每个订单一条流，不同订单交给不同 worker 并行处理。同一条热点流的写入仍要串行。模板的 ReplayGuard 按签发方、受众和服务共享流，单纯增加 API 副本无法提高这条流的写入上限。

### 贡献者排行榜与公开聚合快照 Actor

全仓 5 个全局公开聚合读接口全部由常驻 Kameo actor 托管内存快照，避免浏览器高频刷新对 MongoDB 施加全表聚合压力。这些 actor 共用 [`api/src/snapshots.rs`](../api/src/snapshots.rs) 的周期快照调度：每个 API 副本在启动时立即计算首个快照，随后为自己安排下一次 UTC 整十分钟（`:00 / :10 / :20 / :30 / :40 / :50`）的刷新消息；无人访问时也会照常更新，计时等待期间仍可处理读取消息。聚合失败时保留上次成功快照，首次成功前返回 503；服务退出时在 `main.rs` 统一优雅关闭全部 actor。账本另在 MongoDB 的 `catalogSnapshots` 集合保留一条 `overview`。副本没有内存快照且刷新失败时，从该记录恢复统计和原始时间。

| Kameo Actor | 负责接口 | 读请求是否查询 DB | 更新方式 |
| --- | --- | --- | --- |
| `ContributorBoard` | `GET /api/v1/leaderboard` | 否（纯内存快照，带 `updatedAt`） | 启动 + UTC 每 10 分钟 |
| `CatalogOverviewBoard` | `GET /api/v1/problems/overview` | 否（纯内存快照，带 `updatedAt`） | 启动 + UTC 每 10 分钟 |
| `CatalogTaxonomyBoard` | `GET /api/v1/problems/tags`、`GET /api/v1/problems/subjects` | 否（纯内存完成选中置顶、别名过滤、排序与 100 项截断） | 启动 + UTC 每 10 分钟 |
| `HotProblemsBoard` | `GET /api/v1/problems/hot` | 匿名请求否；已登录请求对当前入选的 ≤20 道题使用投票复合索引，一次聚合读回最新票数和本人的 `voted` | 启动 + UTC 每 10 分钟；`PUT /vote` 新增票后通过内存 `RecordVote` 即时更新排序，发现已结题时内存移除 |

投票或结题先更新处理请求的副本。其他副本在下一个成功的 UTC 整十分钟快照中更新匿名榜和入榜题目。登录用户读取当前入榜题目时，即使请求落在其他副本，也会得到 MongoDB 中的票数；题目详情同样读取持久化投票。

每道已发布的题目最多贡献一分。门户核对题仓受保护 main 的第一父提交历史、原 PR 作者和当前目标的证明或否证回执，把首解的回执 ID 与合入提交固定在题目上。题目详情用这份记录展示作者、PR 和合入提交。匿名接口 `GET /api/v1/leaderboard` 按这份记录的 GitHub 数字 ID 汇总题数，并依原文表述标签给首解分类。每份十分钟快照从全部贡献者中分别选出原文已证（`formalizations`）和猜想或开放问题（`openResolutions`）的正分前 100 人。页面读取同一快照中的两份榜单。v1 响应同时保留原有的总榜字段 `entries`。通过验证的后续解答仍可在个人贡献和题目验证历史中查看。[计分规格](../spec/catalog.zh.md#按被接纳的首解题数比较贡献者)

排行榜页与首页/故事页的命题账本概览条均在打开后立即读快照，并在每个十分钟 UTC 边界自动同步；当新快照仍在生成时保留上次成功内容与时间，稍后补读一次。[计分规格](../spec/catalog.zh.md#按被接纳的首解题数比较贡献者) · [公开聚合 Actor 路线图 #288](https://github.com/the-omega-institute/lean4human/issues/288)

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

**读写分离时按查询选择投影。** 投影 worker 按流 ID 从快照和后续事件恢复状态，再写入带版本的查询文档。按状态筛选、排序、游标分页可用 MongoDB 投影及复合索引。分词、相关性排序和搜索聚合可用 Elasticsearch。两种实现都能重试并防止旧版本覆盖新版本。业务队列负责投递、重试及遗漏流的对账。权限和要求立即看到刚提交写入的判断，直接读取权威状态。[投影实现和示例](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.4.3#构建查询投影)

**自动扩缩容由部署平台执行。** Kubernetes 配置了资源请求和 Metrics API 后，可以用 HPA 按 CPU 扩缩 API 副本。投影 worker 可以按队列积压量或最旧任务等待时间扩缩。副本上限要计入数据库连接预算。模板当前所在的 chrono-cd 租户环境使用固定副本数。平台内部环境支持 `autoscaling: {min_replicas, max_replicas, cpu_utilization}`。本项目尚未测量生产吞吐或自动扩容阈值。[Kubernetes Pod 水平自动扩缩容](https://kubernetes.io/zh-cn/docs/concepts/workloads/autoscaling/horizontal-pod-autoscale/)

存储、快照及两种投影实现都在独立 Rust 库中。模板显式编写业务命令、事件和状态转换。[独立库和可运行的 Kameo 订单示例](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.4.3)
