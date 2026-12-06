use super::*;
use mongodb::{
    bson::{doc, oid::ObjectId, Document},
    error::{ErrorKind, WriteFailure},
    options::{
        Acknowledgment, ClientOptions, CollectionOptions, IndexOptions, ReadConcern,
        ReturnDocument, WriteConcern,
    },
    Client, Collection, Database, IndexModel,
};
use std::future::IntoFuture;
use tokio::sync::OnceCell;

const PROBLEMS: &str = "proofProblems";
pub(crate) const PROOF_RECORDS: &str = "proofRecords";
pub(crate) const PROOF_DUE_INDEX: &str = "proof_receipt_due";
const ID_UNAVAILABLE: ApiError =
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "problem_id_unavailable");
const PROBLEM_ID_PREFIX: &str = "problemIdPrefix";
const PUBLICATION_REQUEST: &str = "publicationRequest";

fn duplicate_key(error: &mongodb::error::Error) -> bool {
    match error.kind.as_ref() {
        ErrorKind::Command(error) => error.code == 11000,
        ErrorKind::Write(WriteFailure::WriteError(error)) => error.code == 11000,
        _ => false,
    }
}

pub struct Store {
    pub db: Database,
    threads: OnceCell<Collection<Document>>,
    grants: OnceCell<Collection<Document>>,
    problems: OnceCell<Collection<Document>>,
    proof_attempts: OnceCell<Collection<Document>>,
    proof_records: OnceCell<Collection<proofs::ProofRecord>>,
}
impl Store {
    pub async fn new(env: &Settings) -> std::result::Result<Self, Box<dyn Error>> {
        let mut opts = ClientOptions::parse(
            env.get("MONGODB_URI")
                .map(String::as_str)
                .unwrap_or("mongodb://127.0.0.1:27018/chrono_app"),
        )
        .await?;
        opts.server_selection_timeout = Some(Duration::from_millis(3500));
        opts.max_pool_size = Some(8);
        opts.max_idle_time = Some(Duration::from_secs(60));
        let client = Client::with_options(opts)?;
        let db = env
            .get("MONGODB_DATABASE")
            .map(|name| client.database(name))
            .or_else(|| client.default_database())
            .unwrap_or_else(|| client.database("chrono_app"));
        Ok(Self {
            db,
            threads: OnceCell::new(),
            grants: OnceCell::new(),
            problems: OnceCell::new(),
            proof_attempts: OnceCell::new(),
            proof_records: OnceCell::new(),
        })
    }
    pub async fn problems(&self) -> Result<&Collection<Document>> {
        self.problems
            .get_or_try_init(|| async {
                let problems = self.durable_collection(PROBLEMS);
                // A case-folded name match always shares the same immutable prefix.
                // Keep the full ID indexed for exact public lookup.
                let indexes = [
                    ("problemId", "proof_problem_id"),
                    (PROBLEM_ID_PREFIX, "proof_problem_id_prefix"),
                    (PUBLICATION_REQUEST, "proof_problem_publication_request"),
                ]
                .map(|(field, name)| {
                    IndexModel::builder()
                        .keys(doc! {field: 1})
                        .options(
                            IndexOptions::builder()
                                .name(name.to_owned())
                                .unique(true)
                                .partial_filter_expression(doc! {field: {"$type": "string"}})
                                .build(),
                        )
                        .build()
                });
                problems.create_indexes(indexes).await?;
                if self.db.name() == "cd_25d5ac8ac4_lean4human" {
                    self.retire_two_publications(&problems).await?;
                }
                let migrated = publishing::migrate_tag_keys(&problems).await?;
                // The operator receipt covers existing deployments on which there is
                // nothing left to migrate. It runs once on catalog initialization.
                match tokio::time::timeout(
                    crate::problems::MAX_TIME,
                    self.tag_migration_receipt(&problems, migrated),
                )
                .await
                {
                    Ok(Ok(receipt)) => eprintln!("Catalog tag migration: {receipt}"),
                    _ => eprintln!(
                        "Catalog tag migration: inventory unavailable (updated {migrated})"
                    ),
                }
                Ok(problems)
            })
            .await
    }

    // Issue #220. Remove this operation after both original objects are verified absent.
    async fn retire_two_publications(&self, problems: &Collection<Document>) -> Result<()> {
        for (id, name, repo, source) in [
            (
                "6b15944abea1b05e02063ba0",
                "L4H-20261206-165850-3BA0-DDMOGScaledSiteArcMinima",
                "1486008472",
                "c870d969ed8f3879fbf74144cfacb4ec2987064f",
            ),
            (
                "6b159456bea1b05e02063ba1",
                "L4H-20261206-165902-3BA1-DDMOGMinimumArcCountWithoutIsolates",
                "1486013455",
                "d6eb2f71aa568ec46b4ad31afbccb503fbd2d808",
            ),
        ] {
            let identity = doc! {
                "_id": ObjectId::parse_str(id).map_err(|_| invalid("invalid_retired_publication"))?,
                "problemId": name, "repository.id": repo, "repository.publicationCommitSha": source,
                "stage": "provisioning", "provisioning.step": "awaiting_target", "publishedRevision": 2_i64,
                "frozen.targetRegistration": {"$exists": false}, "sourceReview": {"$exists": false},
                "target": {"$exists": false}, "proofDecision": {"$exists": false},
            };
            let evidence = doc! {"$or":[{"repositoryId":repo},{"problemId":name}]};
            let receipts = self.durable_collection(PROOF_RECORDS);
            let attempts = self.durable_collection("proofWorkflowAttempts");
            let (proof, attempt) = tokio::try_join!(
                receipts
                    .find_one(evidence.clone())
                    .projection(doc! {"_id":1})
                    .into_future(),
                attempts
                    .find_one(evidence)
                    .projection(doc! {"_id":1})
                    .into_future(),
            )?;
            if proof.is_some() || attempt.is_some() {
                eprintln!("Catalog retirement #220 {name}: preserved, proof evidence present");
                continue;
            }
            let result = problems.delete_one(identity).await?;
            eprintln!(
                "Catalog retirement #220 {name}: no proof entries, deleted {}",
                result.deleted_count
            );
        }
        Ok(())
    }

    pub(crate) async fn tag_migration_receipt(
        &self,
        problems: &Collection<Document>,
        migrated: u64,
    ) -> Result<Value> {
        // Return physical collection names from this app's database, including those
        // left by previous versions. Only the catalog is queried for document counts.
        let mut collections = self.db.list_collection_names().await?;
        collections.sort_unstable();
        let pending = problems
            .count_documents(publishing::pending_tag_migration())
            .await?;
        Ok(json!({
            "collections": collections,
            "updatedProblems": migrated, "pendingProblems": pending,
        }))
    }

    pub async fn freeze_problem(
        &self,
        id: ObjectId,
        slug: &str,
        filter: Document,
        mut publication: Document,
    ) -> Result<Option<Document>> {
        let problems = self.problems().await?;
        for (name, prefix) in problem_ids::candidates(id, slug) {
            publication.insert("problemId", name);
            publication.insert(PROBLEM_ID_PREFIX, prefix);
            match problems
                .find_one_and_update(filter.clone(), doc! {"$set": &publication})
                .return_document(ReturnDocument::After)
                .await
            {
                Ok(updated) => return Ok(updated),
                Err(error) if duplicate_key(&error) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        // The longest suffix and timestamp together identify this ObjectId.
        Err(ID_UNAVAILABLE)
    }

    pub async fn matching_publication(
        &self,
        publisher: &auth::PublicationPublisher<'_>,
        key: &str,
        digest: &str,
    ) -> Result<Option<Document>> {
        let request = publisher
            .request_key(key)
            .map_err(|_| publishing::BAD_DATA)?;
        Ok(self
            .problems()
            .await?
            .find_one(doc! {
                PUBLICATION_REQUEST: request, "publicationDigest": digest,
            })
            .await?)
    }

    pub async fn insert_publication(
        &self,
        publisher: &auth::PublicationPublisher<'_>,
        key: &str,
        slug: &str,
        digest: &str,
        mut row: Document,
    ) -> Result<Document> {
        let request = publisher
            .request_key(key)
            .map_err(|_| publishing::BAD_DATA)?;
        let problems = self.problems().await?;
        let id = ObjectId::new();
        row.extend(doc! {"_id": id, PUBLICATION_REQUEST: &request, "publicationDigest": digest});
        for (name, prefix) in problem_ids::candidates(id, slug) {
            row.insert("problemId", name);
            row.insert(PROBLEM_ID_PREFIX, prefix);
            match problems.insert_one(&row).await {
                Ok(_) => return Ok(row),
                Err(error) if duplicate_key(&error) => {
                    let existing = problems
                        .find_one(doc! {PUBLICATION_REQUEST: &request})
                        .await?;
                    let same_digest = existing
                        .as_ref()
                        .and_then(|row| row.get_str("publicationDigest").ok())
                        == Some(digest);
                    use crate::publication_policy::{id_collision, Collision};
                    match id_collision(existing, same_digest) {
                        Collision::Replay(original) => return Ok(original),
                        Collision::DifferentContent => {
                            return Err(ApiError(StatusCode::CONFLICT, "idempotency_conflict"))
                        }
                        Collision::LongerPrefix => {}
                    }
                    // The request is new. Reserve a longer public ID prefix on collision.
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(ID_UNAVAILABLE)
    }

    fn durable_collection(&self, name: &str) -> Collection<Document> {
        let concern = WriteConcern::builder()
            .w(Acknowledgment::Majority)
            .journal(true)
            .build();
        self.db.collection_with_options(
            name,
            CollectionOptions::builder()
                .write_concern(concern)
                .read_concern(ReadConcern::majority())
                .build(),
        )
    }
    pub fn problems_with_decisions(&self) -> Collection<Document> {
        self.durable_collection(PROBLEMS)
    }

    pub async fn threads(&self) -> Result<&Collection<Document>> {
        self.threads
            .get_or_try_init(|| async {
                let coll = self.db.collection("discussionThreads");
                let indexes = [
                    ("public_feed", doc! {"visibility":1,"_id":-1}),
                    ("owner_feed", doc! {"ownerType":1,"ownerId":1,"_id":-1}),
                ]
                .map(|(name, keys)| {
                    IndexModel::builder()
                        .keys(keys)
                        .options(IndexOptions::builder().name(name.to_owned()).build())
                        .build()
                });
                coll.create_indexes(indexes).await?;
                Ok(coll)
            })
            .await
    }
    pub async fn grants(&self) -> Result<&Collection<Document>> {
        self.grants
            .get_or_try_init(|| async {
                let coll = self.db.collection("discussionOAuthGrants");
                coll.create_index(
                    IndexModel::builder()
                        .keys(doc! {"expiresAt":1})
                        .options(IndexOptions::builder().expire_after(Duration::ZERO).build())
                        .build(),
                )
                .await?;
                Ok(coll)
            })
            .await
    }

    pub async fn proof_attempts(&self) -> Result<&Collection<Document>> {
        self.proof_attempts
            .get_or_try_init(|| async {
                let coll = self.durable_collection("proofWorkflowAttempts");
                coll.create_indexes([
                    IndexModel::builder()
                        .keys(doc! {"expiresAt": 1})
                        .options(IndexOptions::builder().expire_after(Duration::ZERO).build())
                        .build(),
                    IndexModel::builder()
                        .keys(doc! {"receiptDueAt": 1})
                        .options(
                            IndexOptions::builder()
                                .name(PROOF_DUE_INDEX.to_owned())
                                .sparse(true)
                                .build(),
                        )
                        .build(),
                ])
                .await?;
                Ok(coll)
            })
            .await
    }

    pub async fn proof_records(&self) -> Result<&Collection<proofs::ProofRecord>> {
        self.proof_records
            .get_or_try_init(|| async {
                let coll = self.durable_collection(PROOF_RECORDS).clone_with_type();
                coll.create_index(
                    IndexModel::builder()
                        .keys(doc! {"repositoryId": 1, "targetDigest": 1, "proofSha": 1})
                        .options(IndexOptions::builder().unique(true).build())
                        .build(),
                )
                .await?;
                Ok(coll)
            })
            .await
    }

    pub async fn insert_verified_proof(&self, binding: Document, evidence: Document) -> Result<()> {
        let problem_id = evidence
            .get_str("problemId")
            .ok()
            .filter(|id| problem_ids::valid(id))
            .ok_or(CHANGED)?
            .to_owned();
        let registration_fields = [
            ("installationId", "repository.installationId"),
            ("repositoryId", "repository.id"),
            ("targetId", "target.id"),
            ("targetDigest", "target.digest"),
            ("baselineSha", "target.baselineSha"),
        ];
        let equality = registration_fields
            .map(|(source, target)| {
                binding.get_str(source).map(|value| {
                    doc! {"$eq": [format!("${target}"), {"$literal": value}]}
                })
            })
            .into_iter()
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| CHANGED)?;
        let mut registration = problems::ready();
        registration.extend(doc! {"problemId": &problem_id, "$expr": {"$and": equality}});
        let problems = self.problems_with_decisions();
        let collation = problems::catalog_collation();
        let Some(problem) = problems
            .find_one(registration.clone())
            .projection(doc! {"_id": 1, "proofDecision": 1})
            .collation(collation.clone())
            .await?
        else {
            return Err(CHANGED);
        };
        let records = self.proof_records().await?.clone_with_type::<Document>();
        let key = doc! {
            "repositoryId": binding.get_str("repositoryId").map_err(|_| CHANGED)?,
            "targetDigest": binding.get_str("targetDigest").map_err(|_| CHANGED)?,
            "proofSha": evidence.get_str("proofSha").map_err(|_| CHANGED)?,
        };
        registration.insert("_id", problem.get("_id").ok_or(CHANGED)?);
        let mut decided = problem.contains_key("proofDecision");
        let eligible =
            proofs::verified_proofs(proofs::registered_proofs(binding.clone(), &problem_id));
        if !decided {
            // Publish a recovered citation before a crash can leave an earlier-sorting
            // competitor alongside it. Legacy citations already set the public verdict.
            if let Some(prior) = records
                .find_one(eligible.clone())
                .projection(doc! {"_id": 1})
                .sort(doc! {"problemId": 1, "_id": 1})
                .collation(collation.clone())
                .await?
            {
                Self::publish_proof_decision(&problems, &registration, &prior).await?;
                decided = true;
            }
        }

        let mut record = evidence;
        record.extend(binding);
        // Retain the first citation for each commit. The original archive of
        // every verified attempt is stored separately in the attempt inbox.
        records
            .update_one(key.clone(), doc! {"$setOnInsert": record})
            .upsert(true)
            .collation(collation.clone())
            .await?;
        let mut candidate = eligible;
        candidate.extend(key);
        let citation = records
            .find_one(candidate)
            .projection(doc! {"_id": 1})
            .collation(collation)
            .await?
            .ok_or(CHANGED)?;
        if !decided {
            Self::publish_proof_decision(&problems, &registration, &citation).await?;
        }
        Ok(())
    }

    async fn publish_proof_decision(
        problems: &Collection<Document>,
        registration: &Document,
        citation: &Document,
    ) -> Result<()> {
        let collation = problems::catalog_collation();
        // Overlapping publishers can propose different citations. The first durable
        // decision wins, scoped to the original ready registration.
        let mut unset = registration.clone();
        unset.insert("proofDecision", doc! {"$exists": false});
        if problems
            .update_one(
                unset,
                doc! {"$set": {"proofDecision": citation.get_object_id("_id").map_err(|_| CHANGED)?}},
            )
            .collation(collation.clone())
            .await?
            .matched_count
            == 0
        {
            let mut decided = registration.clone();
            decided.insert("proofDecision", doc! {"$type": "objectId"});
            if problems
                .find_one(decided)
                .projection(doc! {"_id": 1})
                .collation(collation)
                .await?
                .is_none()
            {
                return Err(CHANGED);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod retired_publication_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn retires_only_the_two_unadmitted_publications_without_proof_evidence() {
        let settings = Settings::from([
            (
                "MONGODB_URI".into(),
                std::env::var("TEST_MONGODB_URI").unwrap(),
            ),
            (
                "MONGODB_DATABASE".into(),
                format!("retirement_{}", ObjectId::new()),
            ),
        ]);
        let store = Store::new(&settings).await.unwrap();
        let catalog = store.durable_collection(PROBLEMS);
        let first = ObjectId::parse_str("6b15944abea1b05e02063ba0").unwrap();
        let second = ObjectId::parse_str("6b159456bea1b05e02063ba1").unwrap();
        let first_name = "L4H-20261206-165850-3BA0-DDMOGScaledSiteArcMinima";
        let second_name = "L4H-20261206-165902-3BA1-DDMOGMinimumArcCountWithoutIsolates";
        let mut row = doc! {
            "_id":first,"problemId":first_name,
            "repository":{"id":"1486008472","publicationCommitSha":"c870d969ed8f3879fbf74144cfacb4ec2987064f"},
            "publishedRevision":2_i64,"stage":"provisioning","provisioning":{"step":"awaiting_target"},
            "frozen":{"leanStatement":"the original target"}
        };
        catalog.insert_one(row.clone()).await.unwrap();
        row.insert("_id", second);
        row.insert("problemId", second_name);
        row.insert("repository",doc! {"id":"1486013455","publicationCommitSha":"d6eb2f71aa568ec46b4ad31afbccb503fbd2d808"});
        catalog.insert_one(row.clone()).await.unwrap();
        row.insert("_id", ObjectId::new());
        catalog.insert_one(row).await.unwrap();
        let proofs = store.durable_collection(PROOF_RECORDS);
        proofs
            .insert_one(doc! {"repositoryId":"1486008472"})
            .await
            .unwrap();
        let attempts = store.durable_collection("proofWorkflowAttempts");
        attempts
            .insert_one(doc! {"problemId":second_name})
            .await
            .unwrap();
        store.retire_two_publications(&catalog).await.unwrap();
        assert_eq!(catalog.count_documents(doc! {}).await.unwrap(), 3);
        proofs
            .delete_one(doc! {"repositoryId":"1486008472"})
            .await
            .unwrap();
        attempts
            .delete_one(doc! {"problemId":second_name})
            .await
            .unwrap();
        catalog
            .update_one(
                doc! {"_id":second},
                doc! {"$set":{"frozen.targetRegistration":{"kind":"written-result"}}},
            )
            .await
            .unwrap();
        store.retire_two_publications(&catalog).await.unwrap();
        assert!(catalog
            .find_one(doc! {"_id":first})
            .await
            .unwrap()
            .is_none());
        assert!(catalog
            .find_one(doc! {"_id":second})
            .await
            .unwrap()
            .is_some());
        catalog
            .update_one(
                doc! {"_id":second},
                doc! {"$unset":{"frozen.targetRegistration":""}},
            )
            .await
            .unwrap();
        store.retire_two_publications(&catalog).await.unwrap();
        store.retire_two_publications(&catalog).await.unwrap();
        assert_eq!(catalog.count_documents(doc! {}).await.unwrap(), 1);
        store.db.drop().await.unwrap();
    }
}
