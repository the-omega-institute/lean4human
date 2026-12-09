# Architecture and data

**English** · [简体中文](architecture.zh.md)

Follow requests through the web app and API, then choose how your own app acknowledges writes, recovers state and serves queries.

## Runtime architecture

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

Browser requests to `/` load the web interface. Requests to `/api` reach the Rust service on the same HTTPS origin. The API uses NyxID for sign-in and organization roles and MongoDB for OAuth grants and discussions. Each voice call has its own microphone track and WebRTC connection. Hanging up releases both in the browser. [Deployment routing](../infra/chrono-cd/README.md#services) · [Identity and Assistant guide](identity.md)

### Extending the API

Derived sites compose their own navigation and product pages in `web/src/main.tsx`. Call `useAccountShell(page, locale, config)` once at the application root. Place its `menu` in the header and render `content ?? hostPage` in the page outlet. The shell provides the browser account session, title and content for `account`, `admin` and `permission-guide`. A host may add account subpages like `account/agent-activity` and render them with the same session.

The API reads `APP_CONFIG_PATH` (default `../app.config.json`) and the deployment environment into one shared `Application`. The Rust entry point registers that instance with summer-rs and mounts its Axum routes with `WebPlugin`. The public `GET /api/app` handler reads the shared settings through `Component<App>`. Add a business route to the existing router to use the same database and identity verifier. Register its organization action in `permissions::ACTIONS` when the application needs an administrator-managed grant. [Service assembly](../api/src/main.rs) · [Public configuration handler](../api/src/catalog.rs) · [Organization actions](../api/src/permissions.rs)

The host binds `PORT` (default 3001) and serves the finalized router. Bind errors propagate to the process exit. Application-specific workers can run alongside that server. Each protected operation verifies the caller with NyxID and reads the current MongoDB policy. Casbin reuses its compiled enforcer while the policy matches, so an administrator’s edit takes effect on the next request.

### Publishing and proof recovery

Each Lean4Human API replica binds the configured `PORT` and serves the router assembled by summer-web. The same Tokio process also runs the pending publication and proof handlers. All three use the application created at startup, including its MongoDB connection, identity verifier, policy cache and provisioner. New business actions belong in the action registry and in the handler that owns the resource. Browser, Agent Key and service-account requests retain their separate NyxID and Casbin checks. [Process entry point](../api/src/main.rs) · [Registered actions and authorization](../api/src/permissions.rs)

Every API replica uses the same managed MongoDB database for browser sessions, OAuth grants, and durable jobs. Proof receipts are claimed by a conditional lease. Paper inventories advance a durable cursor and use unique statement and target keys to recover a draft after interruption. Publisher completion matches the repository, revision, workflow run and stored event before clearing the inbox entry. A replica that takes over can continue from these records. [Proof receipts](../api/src/proofs.rs) · [Paper delivery](../api/src/papers/execution.rs) · [Publication recovery](../api/src/provisioning.rs)

A reviewer can request a paper from any API replica. The replica reads the dispatcher host and address from shared MongoDB and sends the authenticated caller’s command to the same Kameo mailbox. The mailbox coalesces requests from the same account and reserves candidate seats in memory. Up to four workers check eligibility, write tickets and return durable results independently. A write with an unknown outcome keeps its original ticket and round revision for recovery. The host renews its lease using MongoDB time. Issuing a ticket also compares the lease expiry and the round revision in the database. A unique account index spans the active rounds. After host loss, a subsequent request can take over an expired lease and return the caller’s original assignment. API replicas require private TCP connectivity to the advertised listener. [Dispatcher and takeover](../api/src/paper_dispatch.rs) · [Review eligibility and receipts](../api/src/papers/community.rs)

Competing inventories for one paper share a publication decision. A Kameo actor handles proposals that have met their frozen review threshold. The actor uses chrono-kameo-es to append the selected version to a durable event stream. Two API replicas racing to append at the same revision follow the committed event and recover the same winner. The existing problem publisher uses its stable item key to continue interrupted delivery. [Paper review and delivery](paper-inventories.zh.md)

### ReplayGuard

Each API process starts a ReplayGuard for each configured proxy service. All three guards for the same issuer, audience and service ID open the same durable stream. If two guards race to append at the same version, chrono-kameo-es v0.5.1 reloads the winning events and evaluates the command again. Exactly one request can consume a fresh assertion. A restarted guard loads the shared snapshot and its remaining events. [Actor implementation](../api/src/replay.rs) · [HTTP recovery tests](../api/tests/behavior.rs) · [Durable order example](https://github.com/ChronoAIProject/chrono-kameo-es/blob/v0.5.1/examples/order.rs)

The shared stream holds up to 10,000 unexpired assertion IDs. Three calls using fresh assertions occupy three entries. [Assertion recovery, snapshot and log retention](../api/README.md#assertion-recovery) · [Identity guide](identity.md)

### GitHub App installation limits and file reads

Publication, source review, manual recovery and proof verification share the installation's GitHub API budget. Before sending an installation request, each replica checks the committed pause for that installation and resource. The quota actor uses persist-first commands to record GitHub's deadline. Requests already in flight can still receive a rate-limit response. Publication recovers uncertain writes from its existing checkpoints and GitHub evidence. [Order example](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1/examples/order_cluster) · [Implementation and acceptance](https://github.com/the-omega-institute/lean4human/issues/529)

A private Kameo mailbox coalesces concurrent reads of a file pinned to a commit. MongoDB records the mailbox address and lease for the installation. File reads and paper assignments share one listener per process. The mailbox issues a ticket for the app, installation, permission scope, repository, commit and path. The ticket holder uses its own token to fetch the file and checks the returned path, encoding and size before reporting the result to waiters. Branch references are fetched live. The requesting session retains successful bytes, and the mailbox holds in-flight requests. After host loss, a new host can accept the GET again when the lease expires. [File reads](../api/src/provisioning/file_reads.rs) · [Host takeover](../api/src/file_routing.rs)

## Choosing storage and scaling the service

Choose the point at which a command may return success, then select event storage and a query index.

| Workload | Write path | Success means | Recovery and consistency | Query path | Scale by |
| --- | --- | --- | --- | --- | --- |
| Comments, settings, forms | Conditional MongoDB update | Database acknowledged the write | Atomic document update under the chosen write concern | MongoDB compound index | Stateless API replicas |
| Temporary room or game state | `Entity::memory()` | Local state applied | Reopening starts empty, one owner per entity | Actor memory | Assign rooms or sessions to owners |
| Ordered, single-owner updates | `Entity::write_behind` or `Entity::write_behind_with_queue` + MongoDB or Redis EventStore | Local state applied and queue admission confirmed | See the queue choices below. `flush()` waits for journal and consumption confirmation | Owner memory or persisted projection | Independent streams |
| Order transitions, one-use assertions | `Entity::open` + MongoDB | Expected revision persisted, then state applied | Competing replicas re-evaluate commands. Recover from snapshot and tail | Authoritative state or MongoDB index | Independent order, tenant or service streams |
| Ordered commands with a Redis journal | `Entity::open` + Redis Streams | Expected revision appended with configured disk acknowledgements, then state applied | MongoDB snapshot and event tail. Failover must preserve confirmed writes | Authoritative state or a read model | Independent streams |
| Filtered lists, sorting, cursor pagination | Either persistent event store + `MongoProjection` | Writer acknowledges per its mode. Projection follows | Retry and rebuild versioned documents | MongoDB compound index | Read services and projection consumers |
| Full text, relevance, search aggregations | Either persistent event store + `ElasticsearchProjection` | Writer acknowledges per its mode. Search follows index refresh | External versions protect documents from late workers | Elasticsearch index | Search nodes, index shards and consumers |

### Write-behind queues

Each write-behind stream has one writer. Choose the queue independently of the EventStore. For example, Redis Streams can feed a MongoDB journal with MongoDB snapshots. Memory-only and durable-first actors use their existing constructors. The template’s ReplayGuard uses durable-first writes so that replicas agree on each one-use assertion.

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

| Write queue | When the command succeeds | Recovery after process exit |
| --- | --- | --- |
| Bounded memory (default) | Local state was applied and the FIFO accepted the event | Recover the persisted prefix. Pending events in memory are lost. Suitable for rebuildable counters. |
| Redis Streams | Local state was applied and XADD received AOF confirmation from the primary and configured replicas | Reopen the same dedicated stream. XDEL follows a confirmed journal append. Failover must promote a replica that contains confirmed writes. |
| Kafka (optional feature) | Local state was applied and the idempotent producer received `acks=all` | Reuse the dedicated ordered partition and stable group. Commit the offset after journal confirmation. Set replication and minimum in-sync replicas for the required durability, disable compaction and retain enough time and bytes for the longest outage and backlog. |

All three actor modes share `execute`. Write-behind rejects new commands at capacity and allows one additional in-flight write. A new owner restores the snapshot and journal, then verifies and drains outstanding deliveries before accepting commands. To change queues, stop admission, successfully `flush()` and retire the old writer before transferring ownership. Recover an uncertain enqueue or append using the original queue.

In the order example, set `ORDER_WRITE_MODE=write_behind`. Set `WRITE_QUEUE_PROVIDER` to `memory`, `redis` or `kafka`. The default is `memory`. Redis and Kafka have their own connection settings. For Kafka, enable the Cargo feature `kafka`. [Provider settings and runnable example](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1#执行一条命令)

### Discussion writes and assertion claims

Use ordinary MongoDB documents for discussions, comments and OAuth grants. The template already checks permissions against current documents. Posting a reply returns HTTP 201 after MongoDB acknowledges a conditional update that matches the thread. After an API restart, the next request reads the thread and its replies from the same MongoDB collection. Add API replicas behind the load balancer as traffic grows. Check query plans, connection counts and database capacity alongside API CPU. [Discussion spaces and storage](../api/README.md#discussion-spaces)

Use an event-sourced Kameo actor when commands for the same business entity must agree on their order, or when the business needs to reconstruct past decisions. ReplayGuard records one-use assertions. An order service can put each order in its own stream. Independent streams can run on different workers. A single hot stream still serializes writes. ReplayGuard currently shares a stream per issuer, audience and service, so adding API replicas alone cannot increase that stream’s write capacity.

### Publishing the catalog ledger

The home and story pages need one set of counts for all visitors, refreshed every ten minutes even when the site is idle. MongoDB keeps the latest published result in one document, `catalogSnapshots` with `_id: "overview"`. Each API replica serves `GET /api/v1/problems/overview` with one indexed lookup of the `published` field. The response contains the total public problem count, the unproved, proved and disproved counts, the number of distinct inscribed discoverers, and the time the successful source read began. [Catalog contract](../spec/catalog.json)

1. At startup and at each UTC ten-minute boundary the API replicas attempt to claim the current window. A conditional update on the same document grants one short lease for that window. Only its holder reads the public problems and their verified receipts. It groups verdicts, deduplicates discoverers by numeric GitHub ID and checks that the three verdict counts sum to the total.
2. The holder publishes all five counts and `updatedAt` together with a conditional write that checks the window and claim identity. A normal window needs one source aggregation. If the holder fails, another attempt can take over in the same window after the lease expires. An interrupted computation may run twice, but each window can publish at most once. A superseded attempt cannot replace its successor’s result.
3. While a refresh is running or has failed, readers continue to see the previous complete publication and its original timestamp. The endpoint returns HTTP 503 when the document has no published result or MongoDB cannot serve the read. A successful aggregation over an empty catalog publishes zero counts.

The three API replicas already have a scheduler and database access. Giving them a shared claim avoids the three full scans and divergent responses of per-replica snapshots with a backup. A dedicated worker would add a deployment unit, a rollout credential change and a handover between worker versions. Incremental counters would need to handle changes to previously verified receipts and to the last qualifying inscription for a discoverer. The ten-minute freshness requirement allows a full recomputation from source data. [Deployment manifest](../infra/chrono-cd/release.mjs) · [Deployment credential scope](../infra/chrono-cd/scope.mjs)

During a rolling update, older binaries continue to serve their in-memory result. New replicas attempt publication at startup and share the first successful result. The public response shape is the same across both versions. After rollout, match request IDs to all ready API pods and compare their counts and `updatedAt` within a window. Check that the next window publishes a newer time without a visitor triggering the aggregation. Rolling back to the previous image restores its per-replica behavior and leaves the derived MongoDB document available for a subsequent upgrade. [Materialized view roadmap #428](https://github.com/the-omega-institute/lean4human/issues/428)

### Contributor leaderboard and public aggregation actors

The leaderboard, taxonomy and hot-problem actors each maintain an in-memory snapshot per API replica. They refresh on startup and at UTC ten-minute boundaries, including when no one is browsing. A failed refresh preserves the last successful snapshot. Before the first success their endpoints return HTTP 503. [Periodic snapshot implementation](../api/src/snapshots.rs)

| Kameo actor | Endpoints | MongoDB query on HTTP read | Refresh strategy |
| --- | --- | --- | --- |
| `ContributorBoard` | `GET /api/v1/leaderboard` | None (in-memory snapshot with `updatedAt`) | Startup, accepted-solution or metadata updates, and UTC 10-minute clock |
| `CatalogTaxonomyBoard` | `GET /api/v1/problems/tags`, `GET /api/v1/problems/subjects` | None (selection priority, bookmark aliases, locale sort, and 100-item slice run in memory) | Startup + UTC 10-minute clock |
| `HotProblemsBoard` | `GET /api/v1/problems/hot` | None for guests; signed-in callers use one aggregation over the ballot index for the ≤20 selected IDs to read current totals and their own `voted` flag | Startup + UTC 10-minute clock + in-memory `RecordVote` on new `PUT /vote` upsert and `MarkResolved` on verdict |

A vote or verdict immediately updates the replica that handled it. Other replicas refresh anonymous rankings and membership at their next successful UTC ten-minute snapshot. Signed-in readers see durable totals for the selected candidates even when their request reaches another replica. Problem detail reads also use durable ballots.

Each published problem awards at most one point. The portal verifies the protected main branch's first-parent history, the original PR author and the proof or disproof receipt for the current target. It records the first solution's receipt ID and merge commit on the problem. Problem details expose the author, pull request and merge commit from this record. The anonymous `GET /api/v1/leaderboard` groups these problems by numeric GitHub ID and classifies first solutions by the original statement’s form tags. Each ten-minute snapshot ranks all contributors separately for `formalizations` and `openResolutions`, taking the top 100 positive counts in each category. The page reads both rankings from that snapshot. The v1 response also includes its existing overall ranking in `entries`. Verified updates remain visible in personal contributions and the problem's proof history.

The source of record is `proofProblems` and `proofRecords`. The API uses chrono-kameo-es v0.5.1 `MongoProjection` to write one flat, rebuildable `honorsAcceptedSolutions` row per problem. An invalidated row retains its revision so a late writer cannot restore the old solution. Startup builds the index and backfills in the background. Acceptance, reconciliation and edits to ready metadata update individual rows. Readers use the projection while a majority read confirms its source timestamp and fall back to flat reads of the source collections when the timestamp changes or is unavailable.

HTTP and WebSocket leaderboard readers share the actor's serialized snapshot. Contributor profiles verify their cache with a covered read and load literature only for the requested page. Account honors rechecks the GitHub binding after the proof and paper reads. The catalog overview retains its single-writer `catalogSnapshots` lease and counts flat rows in Rust. The HTTP listener and health check run independently of index creation and backfill.

### Which pages subscribe to WebSockets

| Page and data | Browser delivery | Visibility and consistency |
| --- | --- | --- |
| Contributor leaderboard | `/api/v1/leaderboard/live` sends the latest successful snapshot and subsequent publications. | The two public category rankings share one calculation and timestamp. |
| Home and story proposition ledger | `/api/v1/problems/overview/live` delivers complete totals published in MongoDB. | The lease holder publishes; each replica delivers confirmed results to its connected readers. |
| Home hot problems | `/api/v1/problems/hot/live` signals a change, then the browser calls `GET /api/v1/problems/hot` for its current locale and account. | The notice carries no ballot data. The HTTP query supplies localized titles, totals and the reader’s own `voted` value. Other replicas catch up on the existing refresh schedule. |
| Subject and tag filters, catalog pages | Fetch over HTTP when a filter opens or the query changes. | Results depend on the locale, selection and cursor. The next query reads the refreshed data. |
| Paper rounds and execution, discussions, personal contributions and service grants | Fetch according to the user’s action and identity. | Workers update durable paper state. Detail and private discussions enforce the current reader’s permissions. |
| Assertion replay, repository provisioning and paper assignment actors | Workers expose outcomes through their business records. | Their messages carry internal leases, identity or work assignments. |

These snapshots support readers that can skip intermediate versions. Reconnection obtains the current result. A failed refresh preserves the last successful values and time, and the HTTP read path remains available if a stream fails. The number of readers does not change the producer’s refresh schedule. [Acceptance criteria](../spec/catalog.json) · [Project roadmap #453](https://github.com/the-omega-institute/lean4human/issues/453)


### Cursor pagination and indexes

The template uses summer 0.7.2 and summer-web 0.7.3 to wire the Axum API. The MongoDB Rust driver 3.10.2 runs the discussion queries and creates their indexes. For SQL applications using MySQL, PostgreSQL or SQLite, Summer's SeaORM plugin provides `PaginationExt::page`. It accepts a page number and size, counts the matching rows, then fetches that page with SQL `LIMIT` and `OFFSET`. The MongoDB feed serves the browser's “load more” action with the last visible thread ID as its continuation. [Template dependencies](../api/Cargo.lock) · [Summer WebPlugin](https://docs.rs/summer-web/0.7.3/summer_web/struct.WebPlugin.html) · [Summer SQL pagination](https://github.com/summer-rs/summer-rs/blob/018aeee8c9b483a0f4851f14e9761c876cb544cc/summer-sea-orm/src/pagination.rs#L254) · [SeaORM query](https://github.com/SeaQL/sea-orm/blob/2.0.0-rc.38/src/executor/paginator.rs#L45)

The public feed filters on `visibility: "public"`, sorts by the immutable, unique `_id` descending and reads up to 21 documents. For a page size of 20, the 21st document tells the API to return the 20th ID as `nextCursor`. The next request sends it as `before`, keeps the same space and filters, and adds `_id < ObjectId(before)`. A page with at most 20 matches returns a null cursor. When adapting this to a non-unique sort field, add a stable unique tie-breaker and carry both fields in the cursor, range condition and index. [Thread query](../api/src/discussions.rs) · [Page boundary](../api/src/pagination.rs) · [MongoDB range pagination](https://github.com/mongodb/docs/blob/8240438911cf7b2a75f7609fb9a9f21c0034b05d/source/reference/method/cursor.skip.txt#L113)

The `public_feed` index orders keys by `{visibility: 1, _id: -1}`. The personal and organization feeds use `owner_feed` on `{ownerType: 1, ownerId: 1, _id: -1}`. In both cases equality on the leading fields lets MongoDB seek to the cursor and read the next matching keys in order. [Index definitions](../api/src/store.rs) · [MongoDB compound index ordering](https://github.com/mongodb/docs/blob/8240438911cf7b2a75f7609fb9a9f21c0034b05d/source/tutorial/equality-sort-range-guideline.txt)

To measure a deep page, set `before` in mongosh to the cursor string returned by a preceding page late in a representative public feed. For the first-page measurement, omit the `_id` condition. Keep the data, filters, projection and limit the same for both runs.

```javascript
db.discussionThreads.find(
  { visibility: "public", _id: { $lt: ObjectId(before) } },
  { comments: 0, body: 0 }
).sort({ _id: -1 }).limit(21).explain("executionStats")
```

Check the winning plan to see which index the `IXSCAN` uses and whether a separate `SORT` appears. Expect `public_feed` for this query. The index can supply this order directly. For a full page with more results, compare `totalKeysExamined` and `totalDocsExamined` with the 21 documents returned by the query. Counts close to 21 at both depths show that the server reached the page without scanning through earlier pages. Additional filters may require more candidates. For lists that compute eligibility in an aggregation, measure the complete pipeline, including lookups and filters before the limit. [MongoDB execution statistics](https://github.com/mongodb/docs/blob/8240438911cf7b2a75f7609fb9a9f21c0034b05d/source/reference/explain-results.txt)

### Query projections and autoscaling

For a separate read model, a projection worker reads a snapshot and later events and writes a versioned query document. **MongoDB** supports indexed filtering, sorting and cursor pagination. **Elasticsearch** supports tokenized text, relevance ranking and search aggregations. Both accept retryable updates and preserve newer versions when workers finish out of order. Queue jobs by stream ID, retry failed jobs and reconcile missed streams. Use authoritative state for authorization and decisions that must see a just-committed write. [Projection implementations and examples](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1#构建查询投影)

The deployment platform controls automatic scaling. On Kubernetes with resource requests and the metrics API, an HPA can scale the API Deployment by CPU. A queue-based autoscaler can scale workers by backlog or the age of their oldest pending job. Pick limits against the database connection budget. The chrono-cd tenant deployment used by this template has a fixed replica count. The platform’s internal scope supports `autoscaling: {min_replicas, max_replicas, cpu_utilization}`. Production throughput and autoscaling thresholds for this app have not been measured. [Kubernetes Horizontal Pod Autoscaling](https://kubernetes.io/docs/concepts/workloads/autoscaling/horizontal-pod-autoscale/)

The shared Rust library owns the event and snapshot providers and both projection implementations. The template supplies its own commands and events. [Library and runnable Kameo order example](https://github.com/ChronoAIProject/chrono-kameo-es/tree/v0.5.1)
