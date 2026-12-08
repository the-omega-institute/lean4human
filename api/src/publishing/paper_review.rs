//! Bind independent inventory audits to the same source and Lean bytes consumed
//! by the Problem publication pipeline.
use super::*;
use mathesis_proof_harness::paper::source_review;
use ring::digest::{Context, SHA1_FOR_LEGACY_USE_ONLY};

const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_paper_source_review");
const CHANGED: ApiError = ApiError(StatusCode::CONFLICT, "stale_paper_source_review");

fn field<'a>(doc: &'a Document, key: &str) -> Result<&'a str> {
    doc.get_str(key).map_err(|_| INVALID)
}

/// Ignore display wrappers when comparing a copied assertion with its source.
fn formula_text(value: &str) -> String {
    let compact: String = value
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '$')
        .collect();
    compact
        .replace(r"\displaystyle", "")
        .replace(r"\(", "")
        .replace(r"\)", "")
        .replace(r"\[", "")
        .replace(r"\]", "")
        .trim_end_matches(['.', ',', ';', '。', '，'])
        .to_owned()
}

// An occurrence must reproduce a complete mathematical assertion from this
// point. A symbol or a function name in an author's title is valid metadata.
fn formula_assertions(source: &str) -> Vec<String> {
    let separated = source
        .replace(r"\[", "$")
        .replace(r"\]", "$")
        .replace(r"\(", "$")
        .replace(r"\)", "$")
        .replace("$$", "$");
    source
        .lines()
        .chain(separated.split('$').skip(1).step_by(2))
        .filter(|value| {
            value.contains(['=', '<', '>', '≤', '≥', '≠', '≡', '⇒', '↔', '∈'])
                || value.split('\\').skip(1).any(|command| {
                    let end = command
                        .find(|c: char| !c.is_ascii_alphabetic())
                        .unwrap_or(command.len());
                    matches!(
                        &command[..end],
                        "ge" | "geq"
                            | "le"
                            | "leq"
                            | "ne"
                            | "neq"
                            | "equiv"
                            | "in"
                            | "implies"
                            | "iff"
                    )
                })
        })
        .map(formula_text)
        .filter(|value| value.chars().count() >= 3)
        .collect()
}

pub(crate) fn bibliography(publication: &Value, quote: &str, statement: &str) -> Result<()> {
    let mut assertions = formula_assertions(quote);
    assertions.extend(formula_assertions(statement));
    if assertions.is_empty() {
        return Ok(());
    }
    let copied = |value: &Value| {
        value.as_str().is_some_and(|value| {
            // Only reject an assertion presented as its own block or sentence.
            // A book title can legitimately contain the same mathematical notation.
            let blocks = value.replace(". ", "\n");
            let displays = value.replace(r"\[", "$$").replace(r"\]", "$$");
            std::iter::once(value)
                .chain(displays.split("$$").skip(1).step_by(2))
                .chain(blocks.split(['\n', '。', ':', '：', ';', '；']))
                .map(formula_text)
                .any(|block| assertions.contains(&block))
        })
    };
    let source_copied = copied(&publication["source"])
        || publication["translations"]
            .as_object()
            .is_some_and(|translations| translations.values().any(|t| copied(&t["source"])));
    if source_copied {
        return Err(invalid("paper_formula_in_source"));
    }
    let citation_copied = |r: &Value| copied(&r["citation"]) || copied(&r["locator"]);
    if publication["references"].as_array().is_some_and(|refs| {
        refs.iter().any(|r| {
            citation_copied(r)
                || r["translations"]
                    .as_object()
                    .is_some_and(|ts| ts.values().any(citation_copied))
        })
    }) {
        return Err(invalid("paper_formula_in_reference"));
    }
    Ok(())
}

struct Materials {
    manuscript: String,
    lean: String,
    expected: Value,
    proposal: Value,
    revision: String,
    round_id: ObjectId,
}

impl Materials {
    fn new(round: &Document, point: &Document) -> Result<Self> {
        let decision = point.get_document("disposition").map_err(|_| INVALID)?;
        let publication = decision.get_document("publication").map_err(|_| INVALID)?;
        let round_id = round.get_object_id("_id").map_err(|_| INVALID)?;
        let row = paper_publication(publication, round, point, round_id)?;
        let frozen: Frozen = bson::deserialize_from_document(
            row.get_document("frozen").map_err(|_| INVALID)?.clone(),
        )
        .map_err(|_| INVALID)?;
        let registration = frozen.target_registration.as_ref().ok_or(INVALID)?;
        let locator = field(point, "locator")?;
        let quote = field(point, "quote")?;
        let source_url = field(round, "sourceUrl")?;
        let identity = field(round, "paperIdentity")?;
        let references = row.get_array("references").map_err(|_| INVALID)?;
        if registration.registration.locator != locator
            || frozen.statement != field(point, "statement")?
            || !references.iter().filter_map(|r| r.as_document()).any(|r| {
                r.get_str("locator").ok() == Some(locator)
                    && r.get_str("url")
                        .is_ok_and(|u| u == source_url || u == identity)
            })
        {
            return Err(INVALID);
        }
        let manuscript = String::from_utf8(provisioning::publication_manuscript(&frozen, b""))
            .map_err(|_| INVALID)?;
        let lean = provisioning::lean_file(&frozen).into_owned();
        let proposal =
            serde_json::to_value(decision.get_document("proposal").map_err(|_| INVALID)?)
                .map_err(|_| INVALID)?;
        let clauses = proposal["clauses"].as_array().ok_or(INVALID)?;
        if clauses.is_empty()
            || !clauses.iter().all(|c| {
                c["excerpt"].as_str().is_some_and(|s| {
                    !s.trim().is_empty() && quote.contains(s) && manuscript.contains(s)
                })
            })
        {
            return Err(INVALID);
        }
        // Pre-publication revisions address the actual manuscript as a Git blob.
        // Provider admission subsequently binds the manuscript to a real commit.
        let mut hash = Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
        hash.update(format!("blob {}\0", manuscript.len()).as_bytes());
        hash.update(manuscript.as_bytes());
        let revision: String = hash
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let expected = json!({"kind":registration.registration.kind,"state":"preparing","target_digest":mathesis_verifier::digest(&lean),
            "source":{"revision":revision,"path":"README.md","sha256":mathesis_verifier::digest(&manuscript),"authors":registration.registration.authors,"locator":locator,"prior_credit":registration.registration.prior_credit},
            "reading":registration.reading});
        Ok(Self {
            manuscript,
            lean,
            expected,
            proposal,
            revision,
            round_id,
        })
    }

    fn check(
        &self,
        reviewer: &str,
        source: Option<&str>,
        target: Option<&str>,
        audit: Option<&Value>,
    ) -> Result<()> {
        if source != self.expected["source"]["sha256"].as_str()
            || target != self.expected["target_digest"].as_str()
        {
            return Err(CHANGED);
        }
        let target_digest = target.ok_or(INVALID)?.to_owned();
        let profile = source_review::preparation_profile("mathlib").map_err(|_| BAD_DATA)?;
        let repository = format!("lean4human/paper-{}", self.round_id);
        let mut review = SourceReview {
            reviewer_subject: reviewer.to_owned(),
            submission_digest: String::new(),
            reviewer: review_operation(reviewer, self.round_id, &self.revision),
            source_revision: self.revision.clone(),
            target_digest,
            proposal: self.proposal.clone(),
            audit: audit.ok_or(INVALID)?.clone(),
        };
        provisioning::complete_review_packets(
            &mut review,
            &self.expected,
            &profile["environment"],
            &repository,
            &self.lean,
        )?;
        source_review::prepare_independent(
            &repository,
            &profile,
            "proposition",
            &review.proposal,
            &review.audit,
            &self.manuscript,
        )
        .map_err(|_| INVALID)?;
        Ok(())
    }
}

pub(crate) fn material(round: &Document, point: &Document) -> Result<Value> {
    let m = Materials::new(round, point)?;
    let mut material = json!({"sourceDigest":m.expected["source"]["sha256"],"targetDigest":m.expected["target_digest"],"manuscript":m.manuscript,"lean":m.lean});
    if round.get_bool("reviewBibliography").ok() == Some(true) {
        material["bibliographyCheck"]=json!("Independently compare the source and reference citations, including translations, with the cited work, authors and locator. Report copied theorem formulas, incorrect attribution or locations with faithful=false and field-specific evidence.");
    }
    Ok(material)
}

pub(crate) fn check(
    round: &Document,
    point: &Document,
    reviewer: &str,
    source: Option<&str>,
    target: Option<&str>,
    audit: Option<&Value>,
) -> Result<()> {
    Materials::new(round, point)?.check(reviewer, source, target, audit)
}

pub(crate) fn attestation(round: &Document, point: &Document) -> Result<Document> {
    let m = Materials::new(round, point)?;
    let owner = field(round, "owner")?;
    let locator = field(point, "locator")?;
    let mut accounts = HashSet::new();
    let mut receipts = Vec::new();
    for vote in round.get_array("votes").map_err(|_| INVALID)? {
        let vote = vote.as_document().ok_or(INVALID)?;
        if vote.get_bool("approved").ok() != Some(true) {
            continue;
        }
        let signer = field(vote, "account")?;
        let report = vote.get_document("report").map_err(|_| INVALID)?;
        if round
            .get_array("reviewAuthors")
            .ok()
            .is_some_and(|authors| authors.iter().any(|a| a.as_str() == Some(signer)))
            || signer == owner
            || !accounts.insert(signer)
            || field(report, "paperId")? != m.round_id.to_hex()
            || field(report, "sourceSha256")? != field(round, "sourceSha256")?
            || report.get_bool("complete").ok() != Some(true)
            || field(vote, "id")? != field(report, "assignmentId")?
        {
            return Err(INVALID);
        }
        let mut checks = report
            .get_array("checks")
            .map_err(|_| INVALID)?
            .iter()
            .filter_map(|c| c.as_document())
            .filter(|c| c.get_str("locator").ok() == Some(locator));
        let check = checks.next().ok_or(INVALID)?;
        if checks.next().is_some()
            || check.get_bool("faithful").ok() != Some(true)
            || field(
                check.get_document("disposition").map_err(|_| INVALID)?,
                "kind",
            )? != "create"
        {
            return Err(INVALID);
        }
        let audit = check.get_document("audit").map_err(|_| INVALID)?;
        let value = serde_json::to_value(audit).map_err(|_| INVALID)?;
        m.check(
            signer,
            check.get_str("sourceDigest").ok(),
            check.get_str("targetDigest").ok(),
            Some(&value),
        )?;
        receipts.push(
            doc! {"reviewerKey":signer,"assignmentId":field(vote,"id")?,"audit":audit.clone()},
        );
    }
    if receipts.len() != crate::papers::review_threshold(round)? {
        return Err(INVALID);
    }
    let first = &receipts[0];
    Ok(
        doc! {"sourceDigest":m.expected["source"]["sha256"].as_str().ok_or(INVALID)?,"targetDigest":m.expected["target_digest"].as_str().ok_or(INVALID)?,
        "proposal":document(&m.proposal)?,"reviewerKey":field(first,"reviewerKey")?,"audit":first.get_document("audit").map_err(|_|INVALID)?.clone(),"reviews":receipts},
    )
}

pub(crate) async fn advance(a: &App, row: &Document) -> Result<()> {
    if row.contains_key("sourceReview") {
        return Ok(());
    }
    let id = row.get_object_id("_id").map_err(|_| BAD_DATA)?;
    let attested = row.get_document("paperPreReview").map_err(|_| BAD_DATA)?;
    let origin = row.get_document("paperOrigin").map_err(|_| BAD_DATA)?;
    let round_id = ObjectId::parse_str(field(origin, "roundId")?).map_err(|_| BAD_DATA)?;
    let round = a
        .store
        .durable_collection("papers")
        .find_one(doc! {"_id":round_id})
        .await?
        .ok_or(CHANGED)?;
    let locator = field(origin, "locator")?;
    let point = round
        .get_array("points")
        .map_err(|_| BAD_DATA)?
        .iter()
        .filter_map(|p| p.as_document())
        .find(|p| p.get_str("locator").ok() == Some(locator))
        .ok_or(CHANGED)?;
    if &attestation(&round, point)? != attested {
        return Err(CHANGED);
    }
    let frozen: Frozen =
        bson::deserialize_from_document(row.get_document("frozen").map_err(|_| BAD_DATA)?.clone())
            .map_err(|_| BAD_DATA)?;
    let manuscript = String::from_utf8(provisioning::publication_manuscript(&frozen, b""))
        .map_err(|_| BAD_DATA)?;
    if mathesis_verifier::digest(&manuscript) != field(attested, "sourceDigest")?
        || mathesis_verifier::digest(&provisioning::lean_file(&frozen))
            != field(attested, "targetDigest")?
    {
        return Err(CHANGED);
    }
    let source_revision = field(
        row.get_document("repository").map_err(|_| BAD_DATA)?,
        "publicationCommitSha",
    )?;
    let input = ReviewSubmission {
        revision: row.get_i64("revision").map_err(|_| BAD_DATA)?,
        source_revision: source_revision.into(),
        target_digest: field(attested, "targetDigest")?.into(),
        proposal: serde_json::to_value(attested.get_document("proposal").map_err(|_| BAD_DATA)?)
            .map_err(|_| BAD_DATA)?,
        audit: serde_json::to_value(attested.get_document("audit").map_err(|_| BAD_DATA)?)
            .map_err(|_| BAD_DATA)?,
    };
    let review = make_review(field(attested, "reviewerKey")?.to_owned(), id, &input);
    let (saved, _) = validate_and_save(
        a,
        id,
        input.revision,
        review,
        Some(field(attested, "sourceDigest")?),
    )
    .await
    .map_err(|(status, _)| ApiError(status, "paper_source_review_delivery_failed"))?;
    if saved.is_none() {
        return Err(CHANGED);
    }
    Ok(())
}
