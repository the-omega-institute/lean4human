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
}

impl Changes {
    // verus-boundary cfef862508ba8da2558d4309c153ef7fb7b14f9e6fab1707634425143a8cefbb Normalizes submitted text and applies correction_fields and valid_registration_kind to the supplied attribution.
    fn validate(&mut self) -> Result<()> {
        if !crate::repository_policy::correction_fields(
            self.en.is_some(),
            self.zh.is_some(),
            self.attribution.as_ref().map(|a| a.authors.len()),
        ) {
            return Err(INVALID);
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

    // verus-boundary cd59960f07f4591313974f44803533df76386ad95228113c7eb30eea4d9a8372 Compares stored multilingual text and attribution using changed_registration_kind and correction_differs.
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
        ))
    }

    // verus-boundary 1eb7534bf40c9294cce51dbe14dab1397523a163b923c941c75fd081e5c2efec Copies corrected text and attribution into the frozen and display BSON using changed_registration_kind for the category.
    fn apply(&self, old: &Frozen, previous_revision: &str) -> Result<(Frozen, Document)> {
        let mut corrected = old.clone();
        let frozen_registration = corrected.target_registration.as_mut().ok_or(CONFLICT)?;
        let mut fields = Document::new();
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
        fields.insert("frozen", document(&corrected)?);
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

// verus-boundary 5124795bdb9a13469e34f5d6db5cf1c3ea34be6c91c59fb6d7927167d82722a6 Authenticates a publisher, compares the frozen base with correction_base and conditionally records the request in MongoDB.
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
    if !crate::repository_policy::correction_open(
        row.contains_key("paperPreReview"),
        row.contains_key("sourceReview"),
        row.contains_key("target"),
    ) {
        return Err(CONFLICT);
    }
    let old = frozen(&row)?;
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

// verus-boundary 70e1a41a6f32682ae0e84cebf94a916483d017a3b2e71e2bbc4f1e49459cd04f Commits the corrected frozen fields with a MongoDB compare-and-set after the pinned source update is confirmed.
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
