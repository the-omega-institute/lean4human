use super::*;

const PENDING: &str = "sourceCorrection.changes";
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
#[serde(deny_unknown_fields)]
struct Changes {
    #[serde(skip_serializing_if = "Option::is_none")]
    en: Option<ManuscriptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zh: Option<ManuscriptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attribution: Option<Attribution>,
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
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Correction {
    subject: String,
    digest: String,
    previous_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    changes: Option<Changes>,
}

impl Changes {
    fn validate(&mut self) -> Result<()> {
        if self.en.is_none() && self.zh.is_none() && self.attribution.is_none() {
            return Err(INVALID);
        }
        for text in [self.en.as_mut(), self.zh.as_mut()].into_iter().flatten() {
            check_text(&mut text.statement)?;
            check_text(&mut text.assumptions)?;
        }
        if let Some(attribution) = &mut self.attribution {
            if attribution.authors.is_empty() || attribution.authors.len() > 128 {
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

    fn changes_source(&self, old: &Frozen, row: &Document) -> Result<bool> {
        let registration = old.target_registration.as_ref().ok_or(CONFLICT)?;
        let old_chinese_assumptions = old
            .manuscript
            .as_ref()
            .and_then(|source| source.chinese_assumptions.as_deref())
            .or_else(|| {
                row.get_document("translations")
                    .ok()?
                    .get_document("zh")
                    .ok()?
                    .get_str("assumptions")
                    .ok()
            });
        Ok(self.en.as_ref().is_some_and(|text| {
            old.statement != text.statement
                || old.assumptions != text.assumptions
                || registration
                    .reading
                    .get("en")
                    .and_then(|reading| reading["statement"].as_str())
                    != Some(text.statement.as_str())
        }) || self.zh.as_ref().is_some_and(|text| {
            registration
                .reading
                .get("zh")
                .and_then(|reading| reading["statement"].as_str())
                != Some(text.statement.as_str())
                || old_chinese_assumptions != Some(text.assumptions.as_str())
        }) || self.attribution.as_ref().is_some_and(|attribution| {
            let old = &registration.registration;
            old.authors != attribution.authors
                || old.locator != attribution.locator
                || old.prior_credit != attribution.prior_credit
        }))
    }

    fn apply(&self, old: &Frozen, previous_revision: &str) -> Result<(Frozen, Document)> {
        let mut corrected = old.clone();
        let frozen_registration = corrected.target_registration.as_mut().ok_or(CONFLICT)?;
        let mut fields = Document::new();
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
        });
        fields.insert("frozen", document(&corrected)?);
        Ok((corrected, fields))
    }
}

fn check_text(text: &mut String) -> Result<()> {
    normalize_translation(text, 30_000).map_err(|_| INVALID)?;
    if !complete_text(text) {
        return Err(INVALID);
    }
    Ok(())
}

pub(super) fn pending(row: &Document) -> bool {
    row.get_document("sourceCorrection")
        .is_ok_and(|record| record.contains_key("changes"))
}

pub(crate) fn idle() -> Document {
    doc! {PENDING: {"$exists": false}}
}

fn recorded(row: &Document) -> Result<Option<Correction>> {
    row.get_document("sourceCorrection")
        .ok()
        .map(|record| bson::deserialize_from_document(record.clone()).map_err(|_| BAD_DATA))
        .transpose()
}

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

fn frozen(row: &Document) -> Result<Frozen> {
    let doc = row.get_document("frozen").map_err(|_| CONFLICT)?;
    bson::deserialize_from_document(doc.clone()).map_err(|_| BAD_DATA)
}

fn source_revision(row: &Document) -> Result<&str> {
    row.get_document("repository")
        .and_then(|repository| repository.get_str("publicationCommitSha"))
        .map_err(|_| CONFLICT)
}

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
        if saved.subject == actor.subject && saved.digest == digest {
            return resume(&a, id, row, saved).await;
        }
        if saved.changes.is_some() {
            return Err(CONFLICT);
        }
    }
    if row.contains_key("sourceReview") || row.contains_key("target") {
        return Err(CONFLICT);
    }
    let old = frozen(&row)?;
    if row.get_i64("revision").ok() != Some(request.revision)
        || source_revision(&row)? != request.source_revision
        || mathesis_verifier::digest(&provisioning::lean_file(&old)) != request.target_digest
    {
        return Err(CONFLICT);
    }

    if !request.changes.changes_source(&old, &row)? {
        return Err(INVALID);
    }
    // Check the already registered preparing target before reserving a write.
    let (corrected, _) = request.changes.apply(&old, &request.source_revision)?;
    filter.extend(provisioning::source_correction_filter());
    filter.extend(idle());
    filter.insert("repository.publicationCommitSha", &request.source_revision);
    filter.insert(
        "provisioning.revision",
        row.get_document("provisioning")
            .and_then(|status| status.get_i64("revision"))
            .map_err(|_| CONFLICT)?,
    );
    let checked = a
        .problem_provisioner
        .check_source_correction(filter.clone(), &corrected)
        .await;
    let saved = Correction {
        subject: actor.subject,
        digest,
        previous_revision: request.source_revision,
        changes: Some(request.changes),
    };
    if let Err(error) = checked {
        let row = read(&a, id).await?;
        if same_request(&row, &saved).is_ok() {
            let saved = recorded(&row)?.ok_or(CONFLICT)?;
            return resume(&a, id, row, saved).await;
        }
        return Err(error);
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

pub(super) async fn recover(a: &App, id: ObjectId) -> Result<Response> {
    let row = read(a, id).await?;
    let saved = recorded(&row)?.ok_or(CONFLICT)?;
    resume(a, id, row, saved).await
}

fn same_request(row: &Document, saved: &Correction) -> Result<()> {
    if recorded(row)?
        .is_some_and(|other| other.subject == saved.subject && other.digest == saved.digest)
    {
        Ok(())
    } else {
        Err(CONFLICT)
    }
}

async fn resume(a: &App, id: ObjectId, row: Document, saved: Correction) -> Result<Response> {
    let Some(changes) = &saved.changes else {
        return Ok(view(row)?.into_response());
    };
    let old = frozen(&row)?;
    let (corrected, mut fields) = changes.apply(&old, &saved.previous_revision)?;
    let mut filter = provisioning::source_correction_filter();
    filter.extend(doc! {
        "_id": id, PENDING: {"$exists": true},
        "sourceCorrection.digest": &saved.digest,
        "sourceCorrection.subject": &saved.subject,
        "repository.publicationCommitSha": &saved.previous_revision,
    });
    let outcome = a
        .problem_provisioner
        .apply_source_correction(filter.clone(), &corrected, &saved.digest)
        .await;
    if let Ok(source) = &outcome {
        fields.insert("repository.publicationCommitSha", source);
        fields.insert("stage", "provisioning");
        let updated = a
            .store
            .problems_with_decisions()
            .find_one_and_update(
                filter,
                doc! {
                    "$set": fields,
                    "$unset": {PENDING: "", "provisioning.error": ""},
                    "$inc": {"revision": 1_i64},
                },
            )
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
