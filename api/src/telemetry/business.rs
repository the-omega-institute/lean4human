//! Optional participation projections. Only committed delivery and paper events
//! are inputs. No extra writes, queues or locks on a request path.
use super::{Telemetry, TUNING};
use crate::{
    live,
    problems::overview_view::LedgerView,
    store::{durable_collection, Store},
};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, oid::ObjectId, DateTime, Document},
    options::ReturnDocument,
    Database, IndexModel,
};
use opentelemetry::metrics::Meter;
use std::time::Duration;

const ACCOUNTS: &str = "participationAccounts";
const STATE: &str = "participationSnapshots";
const ID: &str = "participation-v1";
const DAY: i64 = 86_400_000;
const OFFSET: i64 = 8 * 3_600_000;
const BUDGET: Duration = Duration::from_secs(8);

// verus-boundary 3c3559837019cf0332a71a5b861445281d31ef75a252d360ef7182fc34bb0dfe Initializes the metrics-only process, validates the deployment inputs and flushes the SDK on exit.
pub(crate) async fn run(mut env: crate::Settings) -> Result<(), &'static str> {
    if ["MONGODB_URI", "MONGODB_DATABASE", "MONGODB_MAX_POOL_SIZE"]
        .iter()
        .any(|name| env.get(*name).is_none_or(|v| v.trim().is_empty()))
    {
        return Err("stats_database_not_configured");
    }
    env.insert("OTEL_TRACES_EXPORTER".into(), "none".into());
    let mut portal = summer::App::new();
    portal.use_config_str(include_str!("../../config/app.toml"));
    let telemetry = Telemetry::start(&env, &mut portal);
    let result = async {
        let _runtime = portal.build().await.map_err(|_| "initialize_runtime")?;
        let period = TUNING.get().and_then(|t| t.participation_interval_seconds);
        if !crate::runtime_policy::participation_enabled(
            telemetry.metrics.is_some(),
            period.is_some(),
        ) {
            return Err("stats_metrics_not_configured");
        }
        let seconds = period.ok_or("stats_interval_missing")?;
        let store = std::sync::Arc::new(Store::new(&env).await.map_err(|_| "open_database")?);
        let db = store.db.clone();
        let ledger = LedgerView::new(store);
        let meter = opentelemetry::global::meter("lean4human-stats");
        tokio::select! {
            _ = summer::signal::shutdown_signal("stats-worker") => Ok(()),
            _ = collect(&db, &ledger, &meter, seconds) => Err("stats_worker_stopped"),
        }
    }
    .await;
    telemetry.shutdown().await;
    result
}

// verus-boundary e7e04c2383c420448d44524eceb1724e1aba52af1caf452bab6600a22d92c718 Bounds statistics refreshes and reads the existing catalog snapshot independently.
async fn collect(db: &Database, ledger: &LedgerView, meter: &Meter, seconds: u32) {
    let mut prepared = false;
    loop {
        let result = tokio::time::timeout(Duration::from_secs(40), async {
            if !prepared {
                prepare(db).await?;
                prepared = true;
            }
            if let Some(view) = refresh(db, DateTime::now(), seconds).await? {
                record(meter, &view);
            }
            Ok::<_, mongodb::error::Error>(())
        })
        .await;
        if !matches!(result, Ok(Ok(()))) {
            summer::tracing::warn!(event = "participation_refresh_failed");
        }
        if !matches!(
            tokio::time::timeout(BUDGET, ledger.record_metrics(meter)).await,
            Ok(Ok(()))
        ) {
            summer::tracing::warn!(event = "catalog_snapshot_unavailable");
        }
        tokio::time::sleep(Duration::from_secs(seconds.into())).await;
    }
}

// verus-boundary 1766cc5cdd77318da089cf93c38dcc2f2eac34288d4c50d30d705413067a3ec8 Creates the MongoDB last-day index and initializes the shared refresh lease.
async fn prepare(db: &Database) -> mongodb::error::Result<()> {
    // Reuse the existing dispatch history indexes. A missing source index
    // will fail the hinted query instead of allowing an unbounded collection scan.
    durable_collection(db, ACCOUNTS)
        .create_index(IndexModel::builder().keys(doc! {"last":1}).build())
        .await?;
    durable_collection(db, STATE)
        .update_one(
            doc! {"_id":ID},
            doc! {"$setOnInsert":{"until":DateTime::from_millis(0)}},
        )
        .upsert(true)
        .await?;
    Ok(())
}

// Reduce the indexed suffix on the server. A retry after either merge is
// idempotent, including a reconnect that replays the previous local day.
// verus-boundary 164ade8bdef012e14190371a06b3f0fc30dc248078a62d74deceb8c9e9d94338 Executes the indexed MongoDB event projection and idempotent per-account day merge.
async fn project(
    db: &Database,
    source: &str,
    from: DateTime,
    to: DateTime,
    today: i64,
) -> mongodb::error::Result<()> {
    let account = if source == "papers" {
        "$events.account"
    } else {
        "$_id"
    };
    // Pace writes to the shared database. Read only source IDs until their batch
    // is due. Do not advance the snapshot cursor until both projections finish.
    let tuning = TUNING.get();
    let batch = tuning
        .and_then(|v| v.participation_batch_size)
        .unwrap_or(256);
    let pause = tuning
        .and_then(|v| v.participation_batch_pause_ms)
        .unwrap_or(20);
    let mut cursor = durable_collection(db, source)
        .find(doc! {"dispatchEvents.at":{"$gte":from}})
        .projection(doc! {"_id":1})
        .hint(mongodb::options::Hint::Keys(doc! {"dispatchEvents.at":1}))
        .batch_size(batch)
        .max_time(BUDGET)
        .await?;
    loop {
        let mut ids = Vec::with_capacity(batch as usize);
        while ids.len() < batch as usize {
            let Some(mut row) = cursor.try_next().await? else {
                break;
            };
            ids.push(
                row.remove("_id")
                    .ok_or_else(|| mongodb::error::Error::custom("missing source key"))?,
            );
        }
        if ids.is_empty() {
            break;
        }
        let full = ids.len() == batch as usize;
        let pipeline = vec![
            doc! {"$match":{"_id":{"$in":ids}}},
            doc! {"$project":{"events":{"$filter":{"input":"$dispatchEvents","as":"e","cond":{"$and":[
                {"$gte":["$$e.at",from]},{"$lt":["$$e.at",to]},
                {"$in":["$$e.kind",["accepted","completed","issued","reports"]]}
            ]}}}}},
            doc! {"$unwind":"$events"},
            doc! {"$group":{"_id":account,"days":{"$addToSet":{"$toLong":{"$floor":{"$divide":[
                {"$add":[{"$toLong":"$events.at"}, OFFSET]}, DAY
            ]}}}}}},
            doc! {"$match":{"_id":{"$type":"string","$ne":""}}},
            doc! {"$set":{"first":{"$min":"$days"},"last":{"$max":"$days"}}},
            doc! {"$merge":{"into":ACCOUNTS,"on":"_id","whenNotMatched":"insert","whenMatched":[
                {"$set":{"first":{"$min":["$first","$$new.first"]},"last":{"$max":["$last","$$new.last"]},
                 "days":{"$filter":{"input":{"$setUnion":["$days","$$new.days"]},"as":"d",
                     "cond":{"$gte":["$$d",today-29]}}}}}
            ]}},
        ];
        durable_collection(db, source)
            .aggregate(pipeline)
            .hint(mongodb::options::Hint::Keys(doc! {"_id":1}))
            .allow_disk_use(false)
            .max_time(BUDGET)
            .await?
            .try_next()
            .await?;
        if !full {
            break;
        }
        tokio::time::sleep(Duration::from_millis(pause.into())).await;
    }
    Ok(())
}

// verus-boundary 933fbbe443e911895ff88a8b40d16662fb7622ab715945680e8a52b6e83824df Aggregates active days and first-observed cohorts in MongoDB over the last 30 days.
async fn totals(db: &Database, today: i64) -> mongodb::error::Result<Document> {
    let mut fields = doc! {"_id":mongodb::bson::Bson::Null,"mau":{"$sum":1},
    "dau":{"$sum":{"$cond":[{"$in":[today,"$days"]},1,0]}},
    "new":{"$sum":{"$cond":[{"$eq":["$first",today]},1,0]}}};
    for age in [1, 7] {
        let cohort = doc! {"$eq":["$first",today-age]};
        fields.insert(
            format!("cohort_d{age}"),
            doc! {"$sum":{"$cond":[&cohort,1,0]}},
        );
        fields.insert(
            format!("retained_d{age}"),
            doc! {"$sum":{"$cond":[
            {"$and":[cohort,{"$in":[today,"$days"]}]},1,0]}},
        );
    }
    let mut result = durable_collection(db, ACCOUNTS)
        .aggregate([
            doc! {"$match":{"last":{"$gte":today-29}}},
            doc! {"$group":fields},
        ])
        .max_time(BUDGET)
        .await?
        .try_next()
        .await?
        .unwrap_or_default();
    result.remove("_id");
    Ok(result)
}

// Reserve a whole interval before doing work. Publish the high-water mark
// and public counts together, and only while this worker still owns the slot.
// verus-boundary 9bd5fda6204837d71edbed29081c941cdfec3cc682251f3c76184e3a53257727 Takes a MongoDB lease, queries the verified participation_window and conditionally publishes counts.
async fn refresh(
    db: &Database,
    at: DateTime,
    seconds: u32,
) -> mongodb::error::Result<Option<Document>> {
    let state = durable_collection(db, STATE);
    let owner = ObjectId::new();
    let now = at.timestamp_millis();
    let acquired = state.find_one_and_update(doc!{"_id":ID,"until":{"$lte":at}},
        doc!{"$set":{"owner":owner,"until":DateTime::from_millis(now.saturating_add(i64::from(seconds)*1000))}})
        .return_document(ReturnDocument::After).await?;
    let Some(previous) = acquired else {
        return Ok(state
            .find_one(doc! {"_id":ID})
            .await?
            .filter(|v| v.contains_key("published")));
    };
    let start = previous.get_datetime("started").copied().unwrap_or(at);
    let cursor = previous.get_datetime("published").copied().unwrap_or(at);
    let Some((today, lower, overdue)) = crate::runtime_policy::participation_window(
        start.timestamp_millis(),
        cursor.timestamp_millis(),
        now,
    ) else {
        return Err(mongodb::error::Error::custom(
            "invalid participation watermark",
        ));
    };
    let from = DateTime::from_millis(lower);
    let mut gap = previous.get_bool("incomplete").unwrap_or(false) || overdue;
    for source in [live::ledger::COLLECTION, "papers"] {
        gap |= durable_collection(db, source)
            .find_one(doc! {
                "dispatchEvents.at":{"$gte":from},
                "dispatchEvents.0.at":{"$gte":from},
                "dispatchEvents":{"$size":live::history::LIMIT}
            })
            .projection(doc! {"_id":1})
            .hint(mongodb::options::Hint::Keys(doc! {"dispatchEvents.at":1}))
            .max_time(BUDGET)
            .await?
            .is_some();
        project(db, source, from, at, today).await?;
    }
    let counts = totals(db, today).await?;
    state
        .find_one_and_update(
            doc! {"_id":ID,"owner":owner},
            doc! {"$set":{"counts":counts,"started":start,"published":at,"incomplete":gap}},
        )
        .return_document(ReturnDocument::After)
        .await
}

// verus-boundary 3819853c23dd93dd9369997e830267c16f888f35605f3b91a7bd9144ab90fed5 Records fixed aggregate gauges through the OpenTelemetry meter without account attributes.
pub(super) fn record(meter: &Meter, view: &Document) {
    if let (Ok(counts), Ok(time), Ok(start)) = (
        view.get_document("counts"),
        view.get_datetime("published"),
        view.get_datetime("started"),
    ) {
        for field in [
            "dau",
            "mau",
            "new",
            "cohort_d1",
            "retained_d1",
            "cohort_d7",
            "retained_d7",
        ] {
            let value = counts
                .get(field)
                .and_then(|v| v.as_i64().or_else(|| v.as_i32().map(i64::from)))
                .unwrap_or_default();
            meter
                .u64_gauge(format!("lean4human.participation.{field}"))
                .build()
                .record(value.max(0) as u64, &[]);
        }
        for (field, value) in [
            ("updated_at", time.timestamp_millis() / 1000),
            ("started_at", start.timestamp_millis() / 1000),
            (
                "incomplete",
                i64::from(view.get_bool("incomplete").unwrap_or(true)),
            ),
        ] {
            meter
                .u64_gauge(format!("lean4human.participation.{field}"))
                .build()
                .record(value.max(0) as u64, &[]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::tests::mongo_fixture;

    async fn fixture() -> Database {
        let (_, db) = mongo_fixture().await;
        for name in [live::ledger::COLLECTION, "papers"] {
            durable_collection(&db, name)
                .create_index(
                    IndexModel::builder()
                        .keys(doc! {"dispatchEvents.at":1})
                        .options(
                            mongodb::options::IndexOptions::builder()
                                .sparse(true)
                                .build(),
                        )
                        .build(),
                )
                .await
                .unwrap();
        }
        prepare(&db).await.unwrap();
        db
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn project_once_across_replicas_and_singapore_days() {
        let db = fixture().await;
        let time = |ms| DateTime::from_millis(20000 * DAY - OFFSET + ms);
        let read = |at| refresh(&db, at, 60);
        let start = read(time(-180000)).await.unwrap().unwrap();
        assert!(start.get_document("counts").unwrap().is_empty());
        let paper = durable_collection(&db, "papers");
        let ledger = durable_collection(&db, live::ledger::COLLECTION);
        ledger.insert_many([
            doc!{"_id":"a","dispatchEvents":[{"kind":"accepted","at":time(-91000)},{"kind":"completed","at":time(-90000)},{"kind":"accepted","at":time(0)}]},
            doc!{"_id":"c","dispatchEvents":[{"kind":"offered","at":time(-90000)},{"kind":"skipped","at":time(-80000)}]}
        ]).await.unwrap();
        paper
            .insert_one(doc! {"dispatchEvents":[
                {"kind":"issued","at":time(-90000),"account":"a"},
                {"kind":"reports","at":time(500),"account":"a"},
                {"kind":"issued","at":time(510),"account":"b"},
                {"kind":"reports","at":time(7*DAY+1),"account":"b"}
            ]})
            .await
            .unwrap();
        let (one, two) = tokio::join!(read(time(-60000)), read(time(-60000)));
        let expected = doc! {"dau":1,"mau":1,"new":1,"cohort_d1":0,"retained_d1":0,"cohort_d7":0,"retained_d7":0};
        assert!([one.unwrap().unwrap(), two.unwrap().unwrap()]
            .iter()
            .any(|s| s.get_document("counts").unwrap() == &expected));
        let snapshot = read(time(60000)).await.unwrap().unwrap();
        assert_eq!(
            snapshot.get_document("counts").unwrap(),
            &doc! {"dau":2,"mau":2,"new":1,"cohort_d1":1,"retained_d1":1,"cohort_d7":0,"retained_d7":0}
        );
        assert_eq!(snapshot, read(time(62000)).await.unwrap().unwrap());
        let week = read(time(7 * DAY + 60000)).await.unwrap().unwrap();
        let counts = week.get_document("counts").unwrap();
        assert_eq!(counts.get_i32("cohort_d7").unwrap(), 1);
        assert_eq!(counts.get_i32("retained_d7").unwrap(), 1);
        assert!(week.get_bool("incomplete").unwrap());
        let expired = read(time(37 * DAY + 60000)).await.unwrap().unwrap();
        assert!(expired.get_document("counts").unwrap().is_empty());
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "local MongoDB participation volume test"]
    async fn twenty_thousand_participants() {
        let db = fixture().await;
        let time = |ms| DateTime::from_millis(20000 * DAY + ms);
        refresh(&db, time(0), 60).await.unwrap();
        for batch in 0..20 {
            durable_collection(&db,live::ledger::COLLECTION).insert_many((0..1000).map(|i|doc!{
                "_id":format!("synthetic-{batch}-{i}"),
                "dispatchEvents":[{"at":time(1000),"kind":"accepted"},{"at":time(2500),"kind":"completed"}]
            })).await.unwrap();
        }
        for ms in [61000, 122000, 183000] {
            let before = std::time::Instant::now();
            let result = refresh(&db, time(ms), 60).await.unwrap().unwrap();
            let counts = result.get_document("counts").unwrap();
            eprintln!(
                "20k participants, watermark {ms} ms, projection took {:?}",
                before.elapsed()
            );
            for name in ["dau", "mau", "new"] {
                assert_eq!(counts.get_i32(name).unwrap(), 20000);
            }
            assert!(!result.get_bool("incomplete").unwrap());
        }
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn failed_refresh_preserves_cursor_for_replay() {
        let db = fixture().await;
        let time = |ms| DateTime::from_millis(20000 * DAY + ms);
        refresh(&db, time(0), 60).await.unwrap();
        let ledger = durable_collection(&db, live::ledger::COLLECTION);
        let event = doc! {"at":time(1000),"kind":"accepted"};
        ledger
            .insert_one(doc! {"_id":"a","dispatchEvents":vec![event;live::history::LIMIT as usize]})
            .await
            .unwrap();
        let papers = durable_collection(&db, "papers");
        papers.drop_indexes().await.unwrap();
        assert!(refresh(&db, time(60000), 60).await.is_err());
        let cached = refresh(&db, time(65000), 60).await.unwrap().unwrap();
        assert_eq!(cached.get_datetime("published").unwrap(), &time(0));
        papers
            .create_index(
                IndexModel::builder()
                    .keys(doc! {"dispatchEvents.at":1})
                    .build(),
            )
            .await
            .unwrap();
        let result = refresh(&db, time(120000), 60).await.unwrap().unwrap();
        assert_eq!(
            result
                .get_document("counts")
                .unwrap()
                .get_i32("dau")
                .unwrap(),
            1
        );
        assert!(result.get_bool("incomplete").unwrap());
        db.drop().await.unwrap();
    }
}
