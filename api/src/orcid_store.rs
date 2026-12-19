//! One immutable binding is also the account's one-time Paper credit receipt.
use super::*;
use crate::publication_policy::paper_supplements::orcid_pair;
use mongodb::{
    bson::{doc, DateTime},
    options::IndexOptions,
    IndexModel,
};

const COLLECTION: &str = "orcidBindings";
const INVALID: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "invalid_orcid_binding");

pub(crate) struct Receipt {
    pub(crate) orcid: String,
    pub(crate) reward: i32,
}

/// A damaged receipt must not silently become a free credit or a lost one.
// verus-boundary 2f252fbcad28d14207f29c2af7e1eb1a9f58012bbf6b0cf24ae8b422b879336d Reads the account receipt from MongoDB and validates its BSON fields and canonical identifier with orcid_pair.
pub(crate) async fn read(a: &App, key: &str) -> Result<Option<Receipt>> {
    let row = a
        .store
        .durable_collection(COLLECTION)
        .find_one(doc! {"_id":key})
        .await?;
    row.map(|row| {
        let id = row.get_str("orcid").map_err(|_| INVALID)?.to_owned();
        row.get_datetime("linkedAt").map_err(|_| INVALID)?;
        let reward = publication_policy::paper_workflow::orcid_reward(
            row.contains_key("reward"),
            row.get_i32("reward").ok(),
        )
        .ok_or(INVALID)?;
        orcid_pair(papers::orcid(&id).as_ref(), &id)
            .then_some(Receipt { orcid: id, reward })
            .ok_or(INVALID)
    })
    .transpose()
}

/// The primary key prevents changing iDs. The second unique key prevents
/// transferring an iD to another account across concurrent API replicas.
// verus-boundary a152c91f663173a8df397901e856920ecaad050a60bbd233cb70144383c0d1fe Validates orcid_pair, ensures the unique MongoDB index and reconciles duplicate writes against the winning account receipt.
pub(crate) async fn bind(a: &App, key: &str, id: &str) -> Result<bool> {
    let id = id.to_owned();
    if !orcid_pair(papers::orcid(&id).as_ref(), &id) {
        return Err(INVALID);
    }
    let bindings = a.store.durable_collection(COLLECTION);
    bindings
        .create_index(
            IndexModel::builder()
                .keys(doc! {"orcid":1})
                .options(IndexOptions::builder().unique(true).build())
                .build(),
        )
        .await?;
    let reward = papers::orcid_reward(a).await?;
    let receipt = doc! {"_id":key, "orcid":&id,"linkedAt":DateTime::now(),"reward":reward};
    match bindings.insert_one(receipt).await {
        Ok(_) => Ok(true),
        Err(error) if store::duplicate_key(&error) => {
            let previous = read(a, key).await?;
            Ok(orcid_pair(previous.as_ref().map(|r| &r.orcid), &id))
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
#[path = "../tests/orcid_store.rs"]
mod tests;
