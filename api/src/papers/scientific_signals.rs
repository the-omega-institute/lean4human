//! Moderator-only inspection of scientific disagreements in recorded reviews.
use super::*;

#[derive(Default)]
struct Observations {
    dismissed: usize,
    confirmed: usize,
    pending: usize,
    challenged_support: bool,
    example: Option<Value>,
}

// verus-boundary 06b1839dfd57a4c1d483c7721d6c46ed47edf24bf5218f20fae84d5568c086b3 Selects the scientific fields needed from immutable round votes and resolution records.
fn projection() -> Document {
    doc! {
        "paperIdentity":1, "sourceSha256":1, "findings":1,
        "votes.id":1, "votes.account":1, "votes.approved":1,
        "votes.report.checks.locator":1, "votes.report.checks.faithful":1,
        "votes.report.responses.id":1, "votes.report.responses.verdict":1,
        "votes.report.responses.evidence":1,
    }
}

// verus-boundary e54c44fc11f23f38044a34c976083cb8b2745cd4a34e3ea9489c0d01331b499d Decodes round-scoped receipts and locator matches for the verified scientific_attention rule, retaining a checkable source and independent reply.
fn observations(row: &Document, votes: &[&Document], index: usize) -> Result<Observations> {
    let vote = votes[index];
    let account = text_field(vote, "account")?;
    let support = vote.get_bool("approved").map_err(|_| DATA)?;
    let report = vote.get_document("report").map_err(|_| DATA)?;
    let mut result = Observations::default();
    for finding in docs(row, "findings")? {
        let raised = text_field(finding, "raisedBy")?;
        let own = raised == account;
        let status = text_field(finding, "status")?;
        if status == "pending" {
            result.pending += usize::from(own);
            continue;
        }
        let dismissed = status == "dismissed";
        if !dismissed && status != "confirmed" {
            return Err(DATA);
        }
        let finding_id = text_field(finding, "id")?;
        let locator = text_field(finding, "locator")?;
        let resolved = text_field(finding, "resolvedBy")?;
        let origin = votes
            .iter()
            .position(|v| v.get_str("account").ok() == Some(raised))
            .ok_or(DATA)?;
        let witness = votes
            .iter()
            .position(|v| v.get_str("account").ok() == Some(resolved))
            .ok_or(DATA)?;
        let resolution = text_field(finding, "resolutionEvidence")?;
        let resolving_report = votes[witness].get_document("report").map_err(|_| DATA)?;
        let matched_reply = docs(resolving_report, "responses")?.iter().any(|r| {
            r.get_str("id").ok() == Some(finding_id)
                && r.get_str("verdict").ok() == Some(status)
                && r.get_str("evidence").ok() == Some(resolution)
        });
        let independent = origin < witness && raised != resolved && matched_reply;
        if !independent {
            return Err(DATA);
        }
        if own {
            result.dismissed += usize::from(dismissed);
            result.confirmed += usize::from(!dismissed);
        }
        let checks = docs(report, "checks")?;
        let mut matches = checks
            .iter()
            .filter(|check| check.get_str("locator").ok() == Some(locator));
        let faithful = matches
            .next()
            .is_some_and(|c| c.get_bool("faithful").ok() == Some(true));
        let same_point = faithful && matches.next().is_none();
        let Some(signal) = workflow::scientific_attention(
            independent,
            dismissed,
            own,
            index < origin && support,
            same_point,
        ) else {
            continue;
        };
        let kind = match signal {
            workflow::ScientificAttention::Dismissed => "dismissed-finding",
            workflow::ScientificAttention::Challenged => {
                result.challenged_support = true;
                "support-later-challenged"
            }
        };
        if result.example.is_none() {
            result.example = Some(json!({
                "kind":kind, "paperId":id(row)?, "sourceSha256":text_field(row,"sourceSha256")?,
                "reportId":text_field(vote,"id")?, "findingId":finding_id,
                "originReportId":text_field(votes[origin],"id")?, "responseReportId":text_field(votes[witness],"id")?,
                "locator":locator, "claim":text_field(finding,"claim")?,
                "evidence":text_field(finding,"evidence")?, "resolutionEvidence":resolution,
            }));
        }
    }
    Ok(result)
}

// verus-boundary ba03b3f179a8d8a7b6c4b0c96752b4d2f227f2b3e4ee995f398335050253a315 Aggregates an indexed account window through its anchor round, preserving scoped examples and separate denominators.
async fn account_window(
    rounds: &Collection<Document>,
    account: &str,
    anchor: ObjectId,
    report_id: &str,
) -> Result<Value> {
    let mut rows: Vec<Document> = rounds
        .find(doc! {"votes.account":account,"_id":{"$lte":anchor}})
        .sort(doc! {"_id":-1})
        .limit(PAGE as i64 + 1)
        .projection(projection())
        .await?
        .try_collect()
        .await?;
    let more = pagination::retain_page(&mut rows, PAGE).is_some();
    let mut papers = HashSet::new();
    let mut flagged = HashSet::new();
    let mut examples = Vec::new();
    let (mut supports, mut challenged, mut dismissed, mut confirmed, mut pending) = (0, 0, 0, 0, 0);
    for row in &rows {
        let votes = docs(row, "votes")?;
        let index = votes
            .iter()
            .position(|v| v.get_str("account").ok() == Some(account))
            .ok_or(DATA)?;
        supports += usize::from(votes[index].get_bool("approved").map_err(|_| DATA)?);
        let obs = observations(row, &votes, index)?;
        challenged += usize::from(obs.challenged_support);
        dismissed += obs.dismissed;
        confirmed += obs.confirmed;
        pending += obs.pending;
        let identity = row.get_str("paperIdentity").ok();
        if let Some(identity) = identity {
            papers.insert(identity);
        }
        if let Some(example) = obs.example {
            if let Some(identity) = identity {
                flagged.insert(identity);
            }
            examples.push(example);
        }
    }
    Ok(
        json!({"historyUrl":format!("/api/v1/admin/papers/{anchor}/reports/{report_id}/history"),
        "reportsReviewed":rows.len(),"supportReports":supports,"supportReportsLaterChallenged":challenged,
        "dismissedFindings":dismissed,"confirmedFindings":confirmed,"pendingFindings":pending,
        "distinctPapers":papers.len(),"distinctSignalPapers":flagged.len(),"moreHistory":more,"examples":examples}),
    )
}

// verus-boundary af2f1d0d854b9a45a7ca12de99babe2494bb455a71c46bd729bfb44217c9bbcc Reads an indexed page of resolved rounds and follows each distinct matching reviewer to one bounded account history window.
pub(super) async fn read(
    rounds: &Collection<Document>,
    before: Option<&str>,
) -> Result<(Vec<Value>, Option<String>)> {
    let mut filter = doc! {"findings.status":{"$in":["dismissed","confirmed"]}};
    if let Some(before) = before {
        filter.insert("_id", doc! {"$lt":parse_id(before)?});
    }
    let mut rows: Vec<Document> = rounds
        .find(filter)
        .sort(doc! {"_id":-1})
        .projection(projection())
        .limit(PAGE as i64 + 1)
        .await?
        .try_collect()
        .await?;
    let next = pagination::retain_page(&mut rows, PAGE)
        .map(|i| id(&rows[i]))
        .transpose()?;
    let mut seen = HashSet::new();
    let mut summaries = Vec::new();
    for row in &rows {
        let votes = docs(row, "votes")?;
        for (index, vote) in votes.iter().enumerate() {
            let account = text_field(vote, "account")?;
            if !seen.contains(account) && observations(row, &votes, index)?.example.is_some() {
                seen.insert(account);
                summaries.push(
                    account_window(
                        rounds,
                        account,
                        row.get_object_id("_id").map_err(|_| DATA)?,
                        text_field(vote, "id")?,
                    )
                    .await?,
                );
            }
        }
    }
    Ok((summaries, next))
}
