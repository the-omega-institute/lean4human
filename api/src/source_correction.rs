use super::*;

const PENDING: &str = "sourceCorrection.changes";
const REVIEW_CLOSED: &str = "sourceCorrection.reviewClosed";
use crate::provisioning::FailedReviewEvidence;
use crate::repository_policy::FailedReviewPull;
pub(crate) const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "source_correction_conflict");
const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_source_correction");

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Submission {
    revision: i64,
    source_revision: String,
    target_digest: String,
    changes: Changes,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Changes {
    #[serde(skip_serializing_if = "Option::is_none")]
    en: Option<ManuscriptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zh: Option<ManuscriptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attribution: Option<Attribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lean_statement: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManuscriptText {
    statement: String,
    assumptions: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attribution {
    authors: Vec<String>,
    locator: String,
    prior_credit: String,
    #[serde(
        default,
        deserialize_with = "present_optional",
        skip_serializing_if = "Option::is_none"
    )]
    kind: Option<Option<String>>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Correction {
    subject: String,
    digest: String,
    previous_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    changes: Option<Changes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_review: Option<FailedReviewEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_closed: Option<bool>,
}

impl Changes {
    // verus-boundary 0454483b3ba93faebf249ae2bb1343f434d60b3efd34db19a8e1452f0ba81255 Normalizes submitted text and applies correction_fields and valid_registration_kind to the supplied attribution.
    fn validate(&mut self) -> Result<()> {
        if !crate::repository_policy::correction_fields(
            self.en.is_some(),
            self.zh.is_some(),
            self.attribution.as_ref().map(|a| a.authors.len()),
            self.lean_statement.as_ref().map(|lean| lean.trim().len()),
        ) {
            return Err(INVALID);
        }
        if let Some(lean) = &self.lean_statement {
            validate_text(lean, 64 * 1024).map_err(|_| INVALID)?;
        }
        for text in [self.en.as_mut(), self.zh.as_mut()].into_iter().flatten() {
            check_text(&mut text.statement)?;
            check_text(&mut text.assumptions)?;
        }
        if let Some(attribution) = &mut self.attribution {
            if attribution.kind.as_ref().is_some_and(|kind| {
                !crate::repository_policy::valid_registration_kind(
                    kind.as_deref().unwrap_or_default(),
                )
            }) {
                return Err(INVALID);
            }
            for text in attribution
                .authors
                .iter_mut()
                .chain([&mut attribution.locator, &mut attribution.prior_credit])
            {
                check_text(text)?;
            }
        }
        Ok(())
    }

    // verus-boundary b2a97320fd29aea0cfad49f1f3d9596667bef5d99dc66d4d651105d61f794dd9 Compares stored multilingual text and attribution using changed_registration_kind and correction_differs.
    fn changes_source(&self, old: &Frozen) -> Result<bool> {
        let registration = old.target_registration.as_ref().ok_or(CONFLICT)?;
        let old_chinese_assumptions = old
            .manuscript
            .as_ref()
            .and_then(|source| source.chinese_assumptions.as_deref());
        Ok(crate::repository_policy::correction_differs(
            self.en.as_ref().is_some_and(|text| {
                old.statement != text.statement
                    || old.assumptions != text.assumptions
                    || registration
                        .reading
                        .get("en")
                        .and_then(|reading| reading["statement"].as_str())
                        != Some(text.statement.as_str())
            }),
            self.zh.as_ref().is_some_and(|text| {
                registration
                    .reading
                    .get("zh")
                    .and_then(|reading| reading["statement"].as_str())
                    != Some(text.statement.as_str())
                    || old_chinese_assumptions != Some(text.assumptions.as_str())
            }),
            self.attribution.as_ref().is_some_and(|attribution| {
                let old = &registration.registration;
                old.authors != attribution.authors
                    || old.locator != attribution.locator
                    || old.prior_credit != attribution.prior_credit
                    || crate::repository_policy::changed_registration_kind(
                        &old.kind,
                        attribution.kind.as_ref().and_then(Option::as_deref),
                    )
                    .is_some()
            }),
            self.lean_statement
                .as_ref()
                .is_some_and(|lean| lean != &old.lean_statement),
        ))
    }

    // verus-boundary 422cf250cf658b414e69ddfb668044bea1ec96b5bab678d183c8f27db44376cd Copies corrected text and attribution into the frozen and display BSON using changed_registration_kind for the category.
    fn apply(&self, old: &Frozen, previous_revision: &str) -> Result<(Frozen, Document)> {
        let mut corrected = old.clone();
        let frozen_registration = corrected.target_registration.as_mut().ok_or(CONFLICT)?;
        let mut fields = Document::new();
        if let Some(lean) = &self.lean_statement {
            corrected.lean_statement.clone_from(lean);
            fields.insert("leanStatement", lean);
        }
        let mut show_registration_kind = old
            .manuscript
            .as_ref()
            .is_some_and(|manuscript| manuscript.show_registration_kind);
        for (locale, text) in [("en", &self.en), ("zh", &self.zh)] {
            if let Some(text) = text {
                frozen_registration
                    .reading
                    .get_mut(locale)
                    .ok_or(BAD_DATA)?["statement"] = json!(text.statement);
                fields.insert(format!("translations.{locale}.statement"), &text.statement);
                fields.insert(
                    format!("translations.{locale}.assumptions"),
                    &text.assumptions,
                );
            }
        }
        if let Some(text) = &self.en {
            corrected.statement.clone_from(&text.statement);
            corrected.assumptions.clone_from(&text.assumptions);
            fields.insert("statement", &text.statement);
            fields.insert("assumptions", &text.assumptions);
        }
        if let Some(attribution) = &self.attribution {
            let registration = &mut frozen_registration.registration;
            if let Some(kind) = crate::repository_policy::changed_registration_kind(
                &registration.kind,
                attribution.kind.as_ref().and_then(Option::as_deref),
            ) {
                registration.kind = kind.to_owned();
                show_registration_kind = true;
            }
            registration.authors.clone_from(&attribution.authors);
            registration.locator.clone_from(&attribution.locator);
            registration
                .prior_credit
                .clone_from(&attribution.prior_credit);
            fields.insert("targetRegistration", document(registration)?);
        }
        let chinese_assumptions = self
            .zh
            .as_ref()
            .map(|text| text.assumptions.clone())
            .or_else(|| old.manuscript.as_ref()?.chinese_assumptions.clone());
        corrected.manuscript = Some(RevisedManuscript {
            previous_revision: previous_revision.to_owned(),
            chinese_assumptions,
            show_registration_kind,
        });
        Ok((corrected, fields))
    }
}

// verus-boundary 1933bf006b6d1a1afdaaa71578e07a9c064d123ae60b2a4e049861427fbe1106 Maps the publication text validator and complete_text result to the correction endpoint's error.
fn check_text(text: &mut String) -> Result<()> {
    normalize_translation(text, 30_000).map_err(|_| INVALID)?;
    if !complete_text(text) {
        return Err(INVALID);
    }
    Ok(())
}

// verus-boundary ffc16b44895f2f54203fee77416994e10649210eb7f28a9b0df4e0c66860e166 Reads the presence of the nested changes field in a MongoDB correction record.
pub(super) fn pending(row: &Document) -> bool {
    row.get_document("sourceCorrection")
        .is_ok_and(|record| record.contains_key("changes"))
}

// verus-boundary af3ef7f939ef7a923a55e27481655da5a366fbc7dab0cf5e51c6c0583c220a47 Constructs the MongoDB field-absence predicate used in concurrent publication writes.
pub(crate) fn idle() -> Document {
    doc! {PENDING: {"$exists": false}}
}

// verus-boundary 394723a9dab419c85c48ea00dd1bc4761131b0697c1394f46ec95c9dee199486 Deserializes the persisted sourceCorrection BSON record for replay.
fn recorded(row: &Document) -> Result<Option<Correction>> {
    row.get_document("sourceCorrection")
        .ok()
        .map(|record| bson::deserialize_from_document(record.clone()).map_err(|_| BAD_DATA))
        .transpose()
}

// verus-boundary 6fe1673817a4357ec1faca6f8668580f9252ea149bb8aab0f3c7a846b5cece96 Reads a publication by MongoDB id under the admin filter and checks the deleted marker.
async fn read(a: &App, id: ObjectId) -> Result<Document> {
    let mut filter = admin_filter();
    filter.insert("_id", id);
    let row = a
        .store
        .problems_with_decisions()
        .find_one(filter)
        .await?
        .ok_or(MISSING)?;
    ensure_not_deleted(&row)?;
    Ok(row)
}

// verus-boundary 859e4ebcd8be79f1a11f9a7d99f525edd2d051ed6fe415000daca1e704e08ff8 Decodes a publication's frozen BSON payload into the revision used by the correction.
fn frozen(row: &Document) -> Result<Frozen> {
    let doc = row.get_document("frozen").map_err(|_| CONFLICT)?;
    bson::deserialize_from_document(doc.clone()).map_err(|_| BAD_DATA)
}

// verus-boundary a07d19bc85dccccdac91fdf3b75bd0c68cf1c222f7c21bfbf0004735cbe6788e Retrieves the publication commit SHA from the nested repository BSON record.
fn source_revision(row: &Document) -> Result<&str> {
    row.get_document("repository")
        .and_then(|repository| repository.get_str("publicationCommitSha"))
        .map_err(|_| CONFLICT)
}

// verus-boundary 9bd830913cbb192ce7fbf20370fff4081765ff5ea6bef6b3c564214f9669c60c Authenticates a publisher, compares the frozen base with correction_base and conditionally records the request in MongoDB.
pub(super) async fn submit(
    State(a): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body<Submission>,
) -> Result<Response> {
    let actor = auth::publisher(&a, &headers, Method::POST, &permissions::PUBLISH_PROBLEMS).await?;
    let id = parse_id(&id)?;
    let mut request = input(body)?;
    let mut filter = revision_filter(id, request.revision)?;
    request.changes.validate()?;
    let digest = auth::sha256(&serde_json::to_string(&request).map_err(|_| BAD_DATA)?);
    let row = read(&a, id).await?;
    if let Some(saved) = recorded(&row)? {
        if crate::repository_policy::correction_replay(
            saved.subject == actor.subject,
            saved.digest == digest,
        ) {
            return resume(&a, id, row, saved).await;
        }
        if saved.changes.is_some() {
            return Err(CONFLICT);
        }
    }
    let old = frozen(&row)?;
    let after_review = row.contains_key("sourceReview");
    let paper_review = row.contains_key("paperPreReview");
    let admitted = row.contains_key("target");
    let status = row.get_document("provisioning").map_err(|_| CONFLICT)?;
    let failed_admission = row.get_str("stage").ok() == Some("failed")
        && status.get_str("step").ok() == Some("awaiting_target")
        && status
            .get_document("error")
            .and_then(|error| error.get_str("code"))
            .ok()
            == Some("target_admission_conflict");
    let replacing_lean = request.changes.lean_statement.as_ref().is_some_and(|lean| {
        crate::repository_policy::target_replaced(old.lean_statement.as_bytes(), lean.as_bytes())
    });
    if !crate::repository_policy::correction_open(paper_review, after_review, admitted)
        && !crate::repository_policy::failed_review_correction(
            paper_review,
            after_review,
            admitted,
            failed_admission,
            replacing_lean,
        )
    {
        return Err(CONFLICT);
    }
    if !crate::repository_policy::correction_base(
        row.get_i64("revision").ok() == Some(request.revision),
        source_revision(&row)? == request.source_revision,
        mathesis_verifier::digest(&provisioning::lean_file(&old)) == request.target_digest,
    ) {
        return Err(CONFLICT);
    }

    if !request.changes.changes_source(&old)? {
        return Err(INVALID);
    }
    let (corrected, _) = request.changes.apply(&old, &request.source_revision)?;
    let lean_check = request
        .changes
        .lean_statement
        .as_ref()
        .map(|_| validate_frozen_target(&corrected, "/changes/leanStatement"))
        .transpose();
    if let Err(error) = lean_check {
        return Ok(error.into_response());
    }
    // Check the already registered preparing target before reserving a write.
    filter.extend(provisioning::source_correction_filter(after_review));
    filter.extend(idle());
    filter.insert("repository.publicationCommitSha", &request.source_revision);
    bind_snapshot(&mut filter, &row, after_review)?;
    let mut saved = Correction {
        subject: actor.subject,
        digest,
        previous_revision: request.source_revision,
        changes: Some(request.changes),
        failed_review: None,
        review_closed: None,
    };
    match a
        .problem_provisioner
        .check_source_correction(filter.clone())
        .await
    {
        Ok(evidence) if evidence.is_some() == after_review => saved.failed_review = evidence,
        Ok(_) => return Err(CONFLICT),
        Err(error) => {
            let row = read(&a, id).await?;
            if same_request(&row, &saved).is_ok() {
                let saved = recorded(&row)?.ok_or(CONFLICT)?;
                return resume(&a, id, row, saved).await;
            }
            return Err(error);
        }
    }
    let updated = a
        .store
        .problems_with_decisions()
        .find_one_and_update(
            filter,
            doc! {
                "$set": {"sourceCorrection": document(&saved)?},
                "$inc": {"revision": 1_i64, "provisioning.revision": 1_i64},
            },
        )
        .return_document(ReturnDocument::After)
        .await?;
    if let Some(row) = updated {
        return resume(&a, id, row, saved).await;
    }
    let row = read(&a, id).await?;
    same_request(&row, &saved)?;
    let saved = recorded(&row)?.ok_or(CONFLICT)?;
    resume(&a, id, row, saved).await
}

// verus-boundary 728498c3863e15fb1cd31085812f4305f4c12065de6f9f65ca3d165a32b95ceb Reads the durable correction request and resumes the GitHub and MongoDB steps.
pub(super) async fn recover(a: &App, id: ObjectId) -> Result<Response> {
    let row = read(a, id).await?;
    let saved = recorded(&row)?.ok_or(CONFLICT)?;
    resume(a, id, row, saved).await
}

// verus-boundary 2ffda9b1c1e878e7ae08e5a7011ea45ff8c8a89775ad91cf0ff95d18685e7b1f Decodes the stored request and uses correction_replay to match its subject and content digest.
fn same_request(row: &Document, saved: &Correction) -> Result<()> {
    if recorded(row)?.is_some_and(|other| {
        crate::repository_policy::correction_replay(
            other.subject == saved.subject,
            other.digest == saved.digest,
        )
    }) {
        Ok(())
    } else {
        Err(CONFLICT)
    }
}

// verus-boundary 3a2ffa167b9419e7712f4d7252ae25dc1a30ac44b9bbe65d705996fe61387723 Binds the MongoDB selector to the exact provisioning revision, repository and accepted review.
fn bind_snapshot(filter: &mut Document, row: &Document, after_review: bool) -> Result<()> {
    let status = row.get_document("provisioning").map_err(|_| CONFLICT)?;
    let repository = row.get_document("repository").map_err(|_| CONFLICT)?;
    filter.insert(
        "provisioning.revision",
        status.get_i64("revision").map_err(|_| CONFLICT)?,
    );
    for field in ["id", "installationId"] {
        filter.insert(
            format!("repository.{field}"),
            repository.get_str(field).map_err(|_| CONFLICT)?,
        );
    }
    if after_review {
        filter.insert(
            "sourceReview",
            row.get_document("sourceReview")
                .map_err(|_| CONFLICT)?
                .clone(),
        );
    }
    Ok(())
}

// verus-boundary f41a8e812d85f2b16d616d870650e2b1b38df3edfcc2fa36780b61fb7d115586 Persists confirmed PR closure or releases an unused reservation with MongoDB compare-and-set.
async fn settle_failed_review(
    a: &App,
    mut filter: Document,
    evidence: &FailedReviewEvidence,
) -> Result<()> {
    filter.insert(REVIEW_CLOSED, doc! {"$exists": false});
    let state = a
        .problem_provisioner
        .close_failed_source_review(filter.clone(), evidence)
        .await;
    let records = a.store.problems_with_decisions();
    match state {
        Ok(FailedReviewPull::Closed) => {
            if records
                .update_one(filter, doc! {"$set": {REVIEW_CLOSED: true}})
                .await?
                .matched_count
                == 1
            {
                return Ok(());
            }
            Err(CONFLICT)
        }
        Ok(FailedReviewPull::Changed) => {
            records
                .update_one(filter, doc! {"$unset": {"sourceCorrection": ""}})
                .await?;
            Err(CONFLICT)
        }
        Ok(FailedReviewPull::Unknown | FailedReviewPull::Close) => Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "source_correction_unavailable",
        )),
        Err(error) => {
            tracing::warn!(event = "failed_source_review_closure_unconfirmed", code = ?error.code);
            Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "source_correction_unavailable",
            ))
        }
    }
}

// verus-boundary 15ccd7660a429639ba9cb8907d15d3ef72d75b6c72b25256bef62135d4017419 Commits the corrected frozen fields with a MongoDB compare-and-set after the pinned source update is confirmed.
async fn resume(a: &App, id: ObjectId, row: Document, saved: Correction) -> Result<Response> {
    let Some(changes) = &saved.changes else {
        return Ok(view(row)?.into_response());
    };
    let old = frozen(&row)?;
    let (mut corrected, mut fields) = changes.apply(&old, &saved.previous_revision)?;
    let mut filter = provisioning::source_correction_filter(saved.failed_review.is_some());
    bind_snapshot(&mut filter, &row, saved.failed_review.is_some())?;
    filter.extend(doc! {
        "_id": id, PENDING: {"$exists": true},
        "sourceCorrection.digest": &saved.digest,
        "sourceCorrection.subject": &saved.subject,
        "repository.publicationCommitSha": &saved.previous_revision,
    });
    if let Some(evidence) = &saved.failed_review {
        if saved.review_closed != Some(true) {
            if let Err(error) = settle_failed_review(a, filter.clone(), evidence).await {
                let current = read(a, id).await?;
                if !recorded(&current)?.is_some_and(|record| {
                    record.review_closed == Some(true)
                        && crate::repository_policy::correction_replay(
                            record.subject == saved.subject,
                            record.digest == saved.digest,
                        )
                }) {
                    return Err(error);
                }
                if !pending(&current) {
                    return Ok(view(current)?.into_response());
                }
            }
        }
        filter.insert(REVIEW_CLOSED, true);
    }
    let outcome = a
        .problem_provisioner
        .apply_source_correction(
            filter.clone(),
            &corrected,
            &saved.digest,
            saved.failed_review.as_ref(),
        )
        .await;
    if let Ok(source) = &outcome {
        let lean = provisioning::lean_file(&corrected);
        if crate::repository_policy::target_replaced(
            provisioning::lean_file(&old).as_bytes(),
            lean.as_bytes(),
        ) {
            corrected.target_replacement = Some(TargetReplacement {
                subject: saved.subject.clone(),
                source_revision: source.clone(),
                target_digest: mathesis_verifier::digest(&lean),
            });
        } else if let Some(replacement) = &mut corrected.target_replacement {
            // A manuscript-only correction moves the review coordinates for the same Lean bytes.
            replacement.source_revision.clone_from(source);
        }
        fields.insert("frozen", document(&corrected)?);
        fields.insert("repository.publicationCommitSha", source);
        fields.insert("stage", "provisioning");
        let mut update = doc! {
            "$set": fields,
            "$unset": {PENDING: "", "provisioning.error": ""},
            "$inc": {"revision": 1_i64},
        };
        if let Some(evidence) = &saved.failed_review {
            update
                .get_document_mut("$unset")
                .map_err(|_| BAD_DATA)?
                .insert("sourceReview", "");
            update.insert(
                "$push",
                doc! {"supersededSourceReviews": {
                    "review": row.get_document("sourceReview").map_err(|_| CONFLICT)?.clone(),
                    "failure": document(evidence)?,
                    "replacementSourceRevision": source,
                }},
            );
        }
        let updated = a
            .store
            .problems_with_decisions()
            .find_one_and_update(filter, update)
            .return_document(ReturnDocument::After)
            .await?;
        if let Some(row) = updated {
            return Ok(view(row)?.into_response());
        }
    }
    let row = read(a, id).await?;
    same_request(&row, &saved)?;
    if !pending(&row) {
        return Ok(view(row)?.into_response());
    }
    match outcome {
        Err(failure) => Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "source_correction_unavailable",
                "provider": failure,
            })),
        )
            .into_response()),
        Ok(_) => Err(CONFLICT),
    }
}
