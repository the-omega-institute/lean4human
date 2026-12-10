---
name: app-frameworks
description: 在 Chrono App Template 应用中选择并接入网页、Rust API、后台定时任务或串行状态更新时使用。涵盖 Summer 的服务生命周期、Kameo actor 和 MongoDB 读写。
---

# 在模板中接入应用功能

先确定谁触发工作、谁持有状态、读者需要看到多新的结果。从宿主的 `api/Cargo.lock` 和 `web/package-lock.json` 核对所选版本，再选择已有入口。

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
