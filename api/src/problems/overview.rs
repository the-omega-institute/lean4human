use super::{store, ApiError, CatalogOverview, Result, INVALID_RECORD};
use crate::snapshots::WINDOW_MS;
use mongodb::{
    bson::{self, doc, oid::ObjectId, DateTime, Document},
    options::ReturnDocument,
    Collection,
};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};
use summer::tracing;
use tokio::time::Instant;

const OVERVIEW: &str = "overview";
const LEASE_MS: i64 = 30_000;

#[derive(Clone)]
pub(crate) struct LedgerView {
    store: Arc<store::Store>,
    views: Collection<Document>,
    pub(crate) feed: crate::live::Feed,
}

enum Claim {
    Acquired(ObjectId),
    Wait(Duration),
}

// verus-boundary de2200b050130b1cf7568bf15144a4b48d7645a361d26c41058c9b477731b4a6 Convert the BSON clock through the verified window_delay into a Tokio scheduling duration.
fn until_boundary(at: DateTime) -> Duration {
    Duration::from_millis(crate::catalog_policy::portal::window_delay(
        at.timestamp_millis(),
    ))
}

impl LedgerView {
    // verus-boundary d8fe8de3622114bd9edc8c9ba7aacce055827ab400b0a7d34218edf15a2d933c Bind the catalog snapshot MongoDB collection and its live publication sender.
    pub(crate) fn new(store: Arc<store::Store>) -> Self {
        let views = store.durable_collection("catalogSnapshots");
        Self {
            store,
            views,
            feed: Default::default(),
        }
    }

    // verus-boundary a0e1a02db1c48df212f1e0a3a071f70a50841a314d362ac583f8e07d93456596 Decode the currently published overview from its MongoDB document.
    pub(crate) async fn read(&self) -> Result<CatalogOverview> {
        #[derive(Deserialize)]
        struct Published {
            published: Option<CatalogOverview>,
        }

        self.views
            .clone_with_type::<Published>()
            .find_one(doc! {"_id": OVERVIEW})
            .projection(doc! {"_id": 0, "published": 1})
            .await?
            .and_then(|view| view.published)
            .ok_or(INVALID_RECORD)
    }

    // verus-boundary bcf75c0f14718dbc54f96da3774befffe674b485121a4651aba90ab783b40c31 Execute the atomic MongoDB lease update, observe its snapshot and apply ledger_waits_for_boundary to the returned terms.
    async fn claim(&self, at: DateTime, window: i64) -> Result<Claim> {
        let owner = ObjectId::new();
        // Match by the unique _id even when another writer wins the first upsert.
        // The conditional update preserves the currently published result.
        let eligible = doc! {"$and": [
            {"$lt": [{"$ifNull": ["$publishedWindow", null]}, window]},
            {"$lte": [{"$ifNull": ["$claimWindow", null]}, window]},
            {"$lte": [{"$ifNull": ["$leaseUntil", null]}, "$$NOW"]}
        ]};
        let lease = doc! {"owner": owner, "claimWindow": window, "leaseUntil": {"$add": ["$$NOW", LEASE_MS]}};
        let row = self
            .views
            .find_one_and_update(
                doc! {"_id": OVERVIEW},
                vec![doc! {"$replaceWith": {"$cond": [eligible,
                    {"$mergeObjects": ["$$ROOT", lease]},
                    "$$ROOT"
                ]}}],
            )
            .projection(doc! {"owner": 1, "claimWindow": 1, "publishedWindow": 1, "published": 1})
            .upsert(true)
            .return_document(ReturnDocument::After)
            .await?
            .ok_or(INVALID_RECORD)?;
        // All replicas already inspect this row while claiming a window. A
        // follower observes the winner here, including on a standalone MongoDB.
        if let (Ok(version), Ok(document)) = (
            row.get_i64("publishedWindow"),
            row.get_document("published"),
        ) {
            let snapshot: CatalogOverview =
                bson::deserialize_from_document(document.clone()).map_err(|_| INVALID_RECORD)?;
            self.feed.observe(version, window, &snapshot);
        }
        if row.get_object_id("owner").ok() == Some(owner) {
            return Ok(Claim::Acquired(owner));
        }
        let boundary = until_boundary(at);
        if crate::catalog_policy::portal::ledger_waits_for_boundary(
            row.get_i64("publishedWindow").ok(),
            row.get_i64("claimWindow").ok(),
            window,
        ) {
            return Ok(Claim::Wait(boundary));
        }
        Ok(Claim::Wait(
            boundary.min(Duration::from_millis(LEASE_MS as u64)),
        ))
    }

    // verus-boundary bbc418add75b6291444a6ebb209fd75f598e020d6851550011792db054806dca Publish BSON under the owner and lease filter and notify live readers on a matched write.
    async fn publish(
        &self,
        owner: ObjectId,
        window: i64,
        snapshot: &CatalogOverview,
    ) -> Result<bool> {
        let published = bson::serialize_to_document(snapshot).map_err(|_| INVALID_RECORD)?;
        let result = self.views.update_one(
            doc! {"_id": OVERVIEW, "owner": owner, "claimWindow": window, "$expr": {"$gt": ["$leaseUntil", "$$NOW"]}},
            doc! {"$set": {"published": published, "publishedWindow": window},
                  "$unset": {"owner": "", "leaseUntil": "", "claimWindow": ""}},
        ).await?;
        if result.matched_count == 1 {
            self.feed.publish(window, snapshot);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    // verus-boundary aee4c4a04f6d049797722247824ecde4bdf7709169b10114896f1cbfb5d786bc Acquire the MongoDB lease, run the catalog read with a timeout and publish the resulting snapshot.
    pub(crate) async fn refresh(&self, at: DateTime) -> Result<Duration> {
        let start = Instant::now();
        let window = at.timestamp_millis().div_euclid(WINDOW_MS);
        let owner = match self.claim(at, window).await? {
            Claim::Acquired(owner) => owner,
            Claim::Wait(delay) => return Ok(delay.saturating_sub(start.elapsed())),
        };
        let updated_at = at.try_to_rfc3339_string().map_err(|_| INVALID_RECORD)?;
        let snapshot = tokio::time::timeout(
            super::MAX_TIME,
            super::catalog_overview(&self.store, updated_at),
        )
        .await
        .map_err(|_| INVALID_RECORD)??;
        if !self.publish(owner, window, &snapshot).await? {
            // Another writer took over or our own lease expired during the read.
            return Ok(Duration::ZERO);
        }
        tracing::info!(event = "catalog_overview_published", window,
            updated_at = %snapshot.updated_at, total_problems = snapshot.total_problems);
        Ok(until_boundary(at).saturating_sub(start.elapsed()))
    }

    // verus-boundary 8332d9de1f5c4ccead9fc639509f82c4edd5f3814c05f531269d4c96b4d3541f Schedule refreshes using the wall clock and propagate failures to the live feed.
    pub(crate) async fn run(&self) {
        loop {
            let at = DateTime::now();
            let delay = match self.refresh(at).await {
                Ok(delay) => delay,
                Err(ApiError(_, code)) => {
                    self.feed.failed();
                    tracing::warn!(event = "catalog_overview_refresh_failed", code);
                    until_boundary(DateTime::now()).min(Duration::from_millis(LEASE_MS as u64))
                }
            };
            tokio::time::sleep(delay).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn expired_ledger_writer_cannot_publish_after_a_replica_takes_over() {
        let env = crate::Settings::from([
            (
                "MONGODB_URI".into(),
                std::env::var("TEST_MONGODB_URI").unwrap(),
            ),
            (
                "MONGODB_DATABASE".into(),
                format!("rust_api_test_{}", ObjectId::new()),
            ),
        ]);
        use std::sync::Arc;
        let store = Arc::new(store::Store::new(&env).await.unwrap());
        let writer = LedgerView::new(store.clone());
        let successor = LedgerView::new(store.clone());
        let at = DateTime::from_millis(WINDOW_MS * 12);
        let expires = DateTime::from_millis(at.timestamp_millis() + LEASE_MS);
        let Claim::Acquired(first) = writer.claim(at, 12).await.unwrap() else {
            panic!("first writer did not acquire the empty view")
        };
        assert_eq!(
            writer.read().await.err().unwrap().1,
            "catalog_data_unavailable"
        );
        assert!(
            matches!(successor.claim(at, 12).await.unwrap(), Claim::Wait(d) if d == Duration::from_millis(LEASE_MS as u64))
        );

        let mut counts = CatalogOverview {
            updated_at: at.try_to_rfc3339_string().unwrap(),
            total_problems: 0,
            unproved_problems: 0,
            proved_problems: 0,
            disproved_problems: 0,
            inscribed_discoverers: 0,
        };
        writer
            .views
            .update_one(
                doc! {"_id": OVERVIEW, "owner": first},
                doc! {"$set": {"leaseUntil": DateTime::from_millis(0)}},
            )
            .await
            .unwrap();
        assert!(!writer.publish(first, 12, &counts).await.unwrap());
        let Claim::Acquired(second) = successor.claim(expires, 12).await.unwrap() else {
            panic!("expired lease prevented takeover")
        };
        assert!(!writer.publish(first, 12, &counts).await.unwrap());
        counts.updated_at = expires.try_to_rfc3339_string().unwrap();
        assert!(successor.publish(second, 12, &counts).await.unwrap());
        assert!(!writer.publish(first, 12, &counts).await.unwrap());
        assert!(
            matches!(writer.claim(expires, 12).await.unwrap(), Claim::Wait(d) if d == until_boundary(expires))
        );

        let next = DateTime::from_millis(WINDOW_MS * 13);
        assert!(matches!(
            writer.claim(next, 13).await.unwrap(),
            Claim::Acquired(_)
        ));
        let during_refresh = successor.read().await.unwrap();
        assert_eq!(during_refresh.total_problems, 0);
        assert_eq!(during_refresh.updated_at, counts.updated_at);
        store.db.drop().await.unwrap();
    }
}
