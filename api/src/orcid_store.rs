//! One immutable binding is also the account's one-time Paper credit receipt.
use super::*;
use crate::publication_policy::paper_supplements::orcid_pair;
use mongodb::{
    bson::{doc, DateTime, Document},
    options::IndexOptions,
    IndexModel,
};

const COLLECTION: &str = "orcidBindings";
const INVALID: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "invalid_orcid_binding");

/// A damaged receipt must not silently become a free credit or a lost one.
// verus-boundary 4e22f126368471e68e4ecab1b35eaa059f2ba0938c2b7c0d62b97da7c83adbed Reads the account receipt from MongoDB and validates its BSON fields and canonical identifier with orcid_pair.
pub(crate) async fn read(a: &App, key: &str) -> Result<Option<String>> {
    let row = a
        .store
        .durable_collection(COLLECTION)
        .find_one(doc! {"_id":key})
        .await?;
    row.map(|row| {
        let id = row.get_str("orcid").map_err(|_| INVALID)?.to_owned();
        row.get_datetime("linkedAt").map_err(|_| INVALID)?;
        orcid_pair(papers::orcid(&id).as_ref(), &id)
            .then_some(id)
            .ok_or(INVALID)
    })
    .transpose()
}

/// The primary key prevents changing iDs. The second unique key prevents
/// transferring an iD to another account across concurrent API replicas.
// verus-boundary 000d17e9a37a237b52c4887aaded6828060ae83e8fd3cdc8c4e195bd02133a02 Validates orcid_pair, ensures the unique MongoDB index and reconciles duplicate writes against the winning account receipt.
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
    let receipt = doc! {"_id":key, "orcid":&id,"linkedAt":DateTime::now()};
    match bindings.insert_one(receipt).await {
        Ok(_) => Ok(true),
        Err(error) if store::duplicate_key(&error) => {
            Ok(orcid_pair(read(a, key).await?.as_ref(), &id))
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
#[path = "../tests/orcid_store.rs"]
mod tests;
