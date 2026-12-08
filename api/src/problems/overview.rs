use super::{catalog_overview, store, CatalogOverview, PublicProblems, Result, INVALID_RECORD};
use crate::{
    snapshots::WINDOW_MS,
    stats::{COLLECTION, LEDGER, OVERVIEW},
};
use mongodb::{
    bson::{self, doc, oid::ObjectId, DateTime, Document},
    Collection,
};
use serde::Deserialize;
use std::sync::Arc;
use summer::tracing;

const LEASE_MS: i64 = 30_000;

#[derive(Clone)]
pub(crate) struct LedgerView {
    store: Arc<store::Store>,
    problems: Arc<PublicProblems>,
    views: Collection<Document>,
    pub(crate) feed: crate::live::Feed,
}

impl LedgerView {
    pub(crate) fn new(store: Arc<store::Store>, problems: Arc<PublicProblems>) -> Self {
        let views = store.durable_collection(COLLECTION);
        Self {
            store,
            problems,
            views,
            feed: Default::default(),
        }
    }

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

    // Every published pair advances at least one coordinate and never retreats in
    // either. A rolling upgrade can observe legacy writers advancing just the window.
    pub(crate) async fn sync(&self, at: DateTime, row: Option<&Document>) -> Result<()> {
        let window = at.timestamp_millis().div_euclid(WINDOW_MS);
        let revision = row.and_then(|r| r.get_i64(LEDGER).ok()).unwrap_or(0);
        if let Some(row) = row {
            if let Ok(published_window) = row.get_i64("publishedWindow") {
                let published_revision = row.get_i64("publishedLedgerRevision").unwrap_or(0);
                let snapshot: CatalogOverview = bson::deserialize_from_document(
                    row.get_document("published")
                        .map_err(|_| INVALID_RECORD)?
                        .clone(),
                )
                .map_err(|_| INVALID_RECORD)?;
                self.feed.observe(
                    published_window.saturating_add(published_revision),
                    window.saturating_add(revision),
                    &snapshot,
                );
                if published_window >= window && published_revision >= revision {
                    return Ok(());
                }
            }
            if row
                .get_datetime("leaseUntil")
                .is_ok_and(|lease| *lease > at)
            {
                return Ok(());
            }
        }

        let Some(owner) = self.claim(window, revision).await? else {
            return Ok(());
        };
        let updated_at = at.try_to_rfc3339_string().map_err(|_| INVALID_RECORD)?;
        let snapshot =
            catalog_overview(self.problems.collection(&self.store).await?, updated_at).await?;
        if self.publish(owner, window, revision, &snapshot).await? {
            tracing::info!(event = "catalog_overview_published", window, revision,
                updated_at = %snapshot.updated_at, total_problems = snapshot.total_problems);
        }
        Ok(())
    }

    async fn claim(&self, window: i64, revision: i64) -> Result<Option<ObjectId>> {
        let owner = ObjectId::new();
        let published_window = doc! {"$ifNull": ["$publishedWindow", null]};
        let published_revision = doc! {"$ifNull": ["$publishedLedgerRevision", 0]};
        // Recheck the observed row under the database clock. A concurrent business
        // write can advance ledgerRevision at any time. Its next tick stays pending.
        let eligible = doc! {"$and": [
            {"$lte": [&published_window, window]},
            {"$lte": [&published_revision, revision]},
            {"$or": [{"$lt": [published_window, window]}, {"$lt": [published_revision, revision]}]},
            {"$lte": [{"$ifNull": ["$claimWindow", null]}, window]},
            {"$lte": [{"$ifNull": ["$leaseUntil", null]}, "$$NOW"]}
        ]};
        let lease = doc! {"owner": owner, "claimWindow": window, "leaseUntil": {"$add": ["$$NOW", LEASE_MS]}};
        // Match the row by the unique primary key even when two replicas race its creation.
        let result = self.views.update_one(doc! {"_id": OVERVIEW}, vec![
            doc! {"$replaceWith": {"$cond": [eligible, {"$mergeObjects": ["$$ROOT", lease]}, "$$ROOT"]}}
        ]).upsert(true).await?;
        Ok((result.upserted_id.is_some() || result.modified_count == 1).then_some(owner))
    }

    async fn publish(
        &self,
        owner: ObjectId,
        window: i64,
        revision: i64,
        snapshot: &CatalogOverview,
    ) -> Result<bool> {
        let published = bson::serialize_to_document(snapshot).map_err(|_| INVALID_RECORD)?;
        let result = self.views.update_one(
            doc! {"_id": OVERVIEW, "owner": owner, "claimWindow": window, "$expr": {"$gt": ["$leaseUntil", "$$NOW"]}},
            doc! {"$set": {"published": published, "publishedWindow": window, "publishedLedgerRevision": revision},
                  "$unset": {"owner": "", "leaseUntil": "", "claimWindow": ""}},
        ).await?;
        if result.matched_count == 1 {
            self.feed.publish(window.saturating_add(revision), snapshot);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    #[cfg(test)]
    pub(crate) async fn refresh(&self, at: DateTime) -> Result<()> {
        let row = self.views.find_one(doc! {"_id": OVERVIEW}).await?;
        self.sync(at, row.as_ref()).await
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
        let store = Arc::new(store::Store::new(&env).await.unwrap());
        let writer = LedgerView::new(store.clone(), Arc::default());
        let successor = LedgerView::new(store.clone(), Arc::default());
        let at = DateTime::from_millis(WINDOW_MS * 12);
        let expires = DateTime::from_millis(at.timestamp_millis() + LEASE_MS);
        let Some(first) = writer.claim(12, 0).await.unwrap() else {
            panic!("first writer did not acquire the empty view")
        };
        assert_eq!(
            writer.read().await.err().unwrap().1,
            "catalog_data_unavailable"
        );
        assert!(successor.claim(12, 0).await.unwrap().is_none());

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
        assert!(!writer.publish(first, 12, 0, &counts).await.unwrap());
        let Some(second) = successor.claim(12, 0).await.unwrap() else {
            panic!("expired lease prevented takeover")
        };
        assert!(!writer.publish(first, 12, 0, &counts).await.unwrap());
        counts.updated_at = expires.try_to_rfc3339_string().unwrap();
        assert!(successor.publish(second, 12, 0, &counts).await.unwrap());
        assert!(!writer.publish(first, 12, 0, &counts).await.unwrap());
        assert!(writer.claim(12, 0).await.unwrap().is_none());

        // A retained result from a pre-revision writer is current at revision zero.
        writer
            .views
            .update_one(
                doc! {"_id": OVERVIEW},
                doc! {"$unset": {"publishedLedgerRevision": ""}},
            )
            .await
            .unwrap();
        successor.refresh(at).await.unwrap();
        assert_eq!(
            successor.read().await.unwrap().updated_at,
            counts.updated_at
        );

        // A change committed during aggregation survives the first publication.
        crate::stats::record(&store.db, crate::stats::Change::Catalog).await;
        let changed = writer.claim(12, 1).await.unwrap().unwrap();
        assert!(successor.claim(12, 1).await.unwrap().is_none());
        crate::stats::record(&store.db, crate::stats::Change::Catalog).await;
        assert!(writer.publish(changed, 12, 1, &counts).await.unwrap());
        let row = writer
            .views
            .find_one(doc! {"_id": OVERVIEW})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.get_i64(LEDGER).unwrap(), 2);
        assert_eq!(row.get_i64("publishedLedgerRevision").unwrap(), 1);
        assert!(successor.claim(12, 1).await.unwrap().is_none());
        assert!(successor.claim(13, 0).await.unwrap().is_none());
        let newest = successor.claim(12, 2).await.unwrap().unwrap();
        assert!(successor.publish(newest, 12, 2, &counts).await.unwrap());
        assert!(writer.claim(13, 2).await.unwrap().is_some());
        let during_refresh = successor.read().await.unwrap();
        assert_eq!(during_refresh.total_problems, 0);
        assert_eq!(during_refresh.updated_at, counts.updated_at);
        store.db.drop().await.unwrap();
    }
}
