use super::*;
use crate::catalog_policy::HonorClassification;
use crate::snapshots::{PeriodicSnapshot, SnapshotSource};
use axum::{
    extract::State,
    http::{HeaderMap, Method},
    routing::get,
    Json, Router,
};
use kameo::message::{Context, Message};
use mongodb::bson::{doc, DateTime};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use utoipa::ToSchema;

const BAD_DATA: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "leaderboard_unavailable");
const LEADERBOARD_SETTINGS_ID: &str = "leaderboard";
const PARTICIPATION: &str = "leaderboardParticipation";
const BINDING_CHANGED: ApiError = ApiError(StatusCode::CONFLICT, "github_binding_changed");
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "leaderboard_settings_conflict");

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeaderboardEntry {
    github_id: String,
    login: String,
    /// All first accepted solutions, including problems with missing or conflicting form tags.
    accepted_solutions: i64,
    /// First accepted solutions to problems tagged as proved in the original source.
    formalizations: i64,
    /// First accepted solutions to problems tagged as conjectures or open questions.
    open_resolutions: i64,
    other_source_forms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    representative: Option<RepresentativeSolution>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RepresentativeSolution {
    problem_id: String,
    verdict: proofs::ProofVerdict,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_en: Option<String>,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_zh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    verified_at: Option<String>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecentHighlight {
    problem_id: String,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_en: Option<String>,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_zh: Option<String>,
    verdict: proofs::ProofVerdict,
    #[serde(flatten)]
    classification: HonorClassification,
    #[schema(format = DateTime)]
    verified_at: String,
    proof_sha: String,
    pull_request_number: String,
    author: proofs::ProofAuthor,
}

// verus-boundary 648a5221f97b3ba706adbc04f25f5a76883d471515c60ac4f57bfb1c2ab3f219 Decode optional title text through serde's custom deserializer.
fn nonblank_title<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(input)?
        .filter(|title| crate::publishing::readable_plain(title).is_some()))
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeaderboardTotals {
    discoverers: u64,
    accepted_solutions: u64,
    formalizations: u64,
    open_resolutions: u64,
    uncategorized: u64,
    other_source_forms: u64,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CategoryEntry {
    github_id: String,
    login: String,
    /// Number of first accepted solutions in this category.
    count: i64,
    /// The most recently verified first solution in this category (ties use ascending problem ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    representative: Option<RepresentativeSolution>,
}

#[derive(Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Rankings {
    /// Overall top 100 by accepted solution count.
    entries: Vec<LeaderboardEntry>,
    /// Official works are shown here regardless of the author's personal ranking preference.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    official_entries: Vec<LeaderboardEntry>,
    /// Top 100 with a positive count of solutions to results proved in the original source.
    formalizations: Vec<CategoryEntry>,
    /// Top 100 with a positive count of solutions to original conjectures or open questions.
    open_resolutions: Vec<CategoryEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recent_highlights: Option<Vec<RecentHighlight>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    totals: Option<LeaderboardTotals>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Leaderboard {
    /// UTC time at which this successful read began.
    #[schema(format = DateTime)]
    updated_at: String,
    #[serde(flatten)]
    rankings: Rankings,
}

pub(super) type ContributorBoard = PeriodicSnapshot<ContributorSource>;

pub(super) struct ContributorSource(
    pub(super) Arc<store::Store>,
    pub(super) live::Feed,
    pub(super) bool,
);

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct OfficialLeaderboardSettings {
    revision: i64,
    official_ids: Vec<String>,
    /// Public first-solution authors, including those outside every top 100.
    candidates: Vec<proofs::ProofAuthor>,
}

#[derive(Default, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct OfficialLeaderboardUpdate {
    revision: i64,
    official_ids: Vec<String>,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Participation {
    github_id: String,
    participating: bool,
    revision: i64,
}

impl SnapshotSource for ContributorSource {
    type Snapshot = Arc<Leaderboard>;
    type Changes = ();
    const UNAVAILABLE: ApiError = BAD_DATA;
    const TIMING_OPERATION: &'static str = "snapshot_contributors";

    // verus-boundary 16a2ee8424b8aaabf5205acb895e03dbaef0bedae7b5d55aa314ae263d6461e5 Expose the configured snapshot scheduler mode to the Kameo startup adapter.
    fn shared(&self) -> bool {
        self.2
    }

    // verus-boundary ded01196440aaa7e741ca61aa6dc764252801a8f6af6ada019f659b1a6b4efce Load the MongoDB contributor snapshot and publish it to the live feed.
    async fn load(&self, at: DateTime) -> Result<Self::Snapshot> {
        let result = Self::compute(&self.0, at).await;
        match &result {
            Ok(snapshot) => self.1.publish(at.timestamp_millis(), snapshot.as_ref()),
            Err(_) => self.1.failed(),
        }
        result
    }
}

impl ContributorSource {
    // verus-boundary f9e7f343955dc8d34e9c09dcdd58c0da71d60fe6ab070fd802267b7096ace006 Read and deserialize the MongoDB settings document, rejecting invalid persisted IDs through proofs::decimal.
    async fn selection(store: &store::Store) -> Result<OfficialLeaderboardUpdate> {
        let saved = store
            .durable_collection("settings")
            .find_one(doc! {"_id": LEADERBOARD_SETTINGS_ID})
            .projection(doc! {"_id": 0, "revision": 1, "officialIds": 1})
            .await?;
        let Some(document) = saved else {
            return Ok(Default::default());
        };
        let selection: OfficialLeaderboardUpdate =
            mongodb::bson::deserialize_from_document(document).map_err(|_| BAD_DATA)?;
        if selection.revision < 1 || !selection.official_ids.iter().all(|id| proofs::decimal(id)) {
            return Err(BAD_DATA);
        }
        Ok(selection)
    }

    // verus-boundary bcebad312e286d2d2564771c1125a374bb6db800c69173273337994fb8a82dbe Read the current MongoDB honors projection or project the catalog from its source collections.
    async fn rows(store: &store::Store) -> Result<Vec<proofs::CatalogRow>> {
        let stamp = honors_projection::stamp(store).await.ok().flatten();
        match store.honors_projection.read(store, None, stamp).await {
            Some(rows) => Ok(rows),
            None => proofs::project_catalog(store, true).await,
        }
    }

    // verus-boundary ec314d1dfddb2c0a4c9e2ccde33ac135e6517acdf30229c78ada4eb274306893 Run the MongoDB catalog and settings reads under one Tokio deadline.
    async fn inputs(
        store: &store::Store,
    ) -> Result<(Vec<proofs::CatalogRow>, OfficialLeaderboardUpdate)> {
        tokio::time::timeout(Duration::from_secs(8), async {
            tokio::try_join!(Self::rows(store), Self::selection(store))
        })
        .await
        .map_err(|_| BAD_DATA)?
    }

    // verus-boundary cb20cad16bc421ab1059d68f19fd96b79eb832212969a510266b27d33c070e8b Stream only opted-out IDs from the MongoDB preference collection for snapshot construction.
    async fn opted_out(store: &store::Store) -> Result<HashSet<String>> {
        let mut cursor = store
            .durable_collection(PARTICIPATION)
            .find(doc! {"participating": false})
            .projection(doc! {"_id": 1})
            .await?;
        let mut ids = HashSet::new();
        while cursor.advance().await? {
            let doc = cursor.deserialize_current()?;
            ids.insert(doc.get_str("_id").map_err(|_| BAD_DATA)?.to_owned());
        }
        Ok(ids)
    }

    // verus-boundary d672fae647cd690fd8a318dd07a45594c2e3092cd8d6e2355d2fe18df39ecaca Read the catalog from MongoDB under a deadline and construct the dated leaderboard snapshot.
    async fn compute(store: &store::Store, at: DateTime) -> Result<Arc<Leaderboard>> {
        let updated_at = at.try_to_rfc3339_string().map_err(|_| BAD_DATA)?;
        let ((rows, selection), opted_out) = tokio::try_join!(Self::inputs(store), async {
            tokio::time::timeout(Duration::from_secs(8), Self::opted_out(store))
                .await
                .map_err(|_| BAD_DATA)?
        })?;
        let official_ids = selection.official_ids.into_iter().collect();
        Ok(Arc::new(Leaderboard {
            updated_at,
            rankings: rank(rows, &official_ids, &opted_out)?,
        }))
    }
}

// verus-boundary 4c0006a87d16ddfdb5dd840e294f337a8ee24ff7bb00a0d56748ed78cfe19560 Load contributor ranks from the existing verified MongoDB projection and serialize the bounded public board.
pub(super) async fn build_shared(app: &App) -> Result<Vec<u8>> {
    let result = ContributorSource::compute(&app.store, DateTime::now()).await?;
    serde_json::to_vec(result.as_ref()).map_err(|_| BAD_DATA)
}

struct ApplyShared(Arc<Leaderboard>);

impl Message<ApplyShared> for ContributorBoard {
    type Reply = ();

    // verus-boundary 11f0551457209a55350c1165fe31e73ddc4cfff08a86248567284a27aec1dd0c Install the fenced board in the actor and publish it to the WebSocket feed.
    async fn handle(&mut self, shared: ApplyShared, _: &mut Context<Self, ()>) {
        self.source.1.replace_shared(shared.0.as_ref());
        self.replace(shared.0);
    }
}

// verus-boundary d22b30fa1b61e6203698034a5f745f81b189aa591f0cf607ff654d4b23ad22f6 Decode the shared contributor board and await the local Kameo consumer.
pub(super) async fn apply_shared(app: &App, bytes: &[u8]) -> Result<()> {
    let board = serde_json::from_slice(bytes).map_err(|_| BAD_DATA)?;
    app.leaderboard
        .ask(ApplyShared(Arc::new(board)))
        .await
        .map_err(|_| BAD_DATA)
}

// verus-boundary 328f8679d35dc981f3a5bb895e4e22f576ccf13dac76fceb47084362df77c131 Supply decimal parsing and HashSet membership observations to selectable_author and map rejection to HTTP 400.
fn validate_selection(ids: &[String], known: &HashSet<&str>) -> Result<()> {
    let mut unique = HashSet::new();
    for id in ids {
        if !crate::catalog_policy::portal::selectable_author(
            proofs::decimal(id),
            known.contains(id.as_str()),
            unique.insert(id),
        ) {
            return Err(invalid("invalid_official_leaderboard_ids"));
        }
    }
    Ok(())
}

// verus-boundary b67c805cb7801fc19dd5c659c17d78042f39bdceb9491064731539f939d88cf2 Decode public author projections and serialize the latest recorded login per ID using receipt login_order.
async fn settings(store: &store::Store) -> Result<OfficialLeaderboardSettings> {
    let (rows, selection) = ContributorSource::inputs(store).await?;
    let mut latest: HashMap<&str, &proofs::ProjectionReceipt> = HashMap::new();
    for row in &rows {
        let Some(receipt) = row.accepted.as_deref() else {
            continue;
        };
        let author = receipt.author().ok_or(BAD_DATA)?;
        let current = latest.entry(&author.github_id).or_insert(receipt);
        if current.login_order() < receipt.login_order() {
            *current = receipt;
        }
    }
    let mut candidates = latest
        .into_values()
        .map(|receipt| receipt.author().cloned().ok_or(BAD_DATA))
        .collect::<Result<Vec<_>>>()?;
    candidates.sort_unstable_by(|a, b| {
        a.login
            .cmp(&b.login)
            .then_with(|| a.github_id.cmp(&b.github_id))
    });
    Ok(OfficialLeaderboardSettings {
        revision: selection.revision,
        official_ids: selection.official_ids,
        candidates,
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/leaderboard/settings",
    operation_id = "readOfficialLeaderboardSettings",
    security(("BrowserSession" = [])),
    responses((status = 200, body = OfficialLeaderboardSettings, description = "Official GitHub accounts displayed independently of community ranking preferences."))
)]
// verus-boundary 41f4e0e601049f3f1c905992519465c01a4a5de2130c84433f1db37c9395f55a Authenticate the browser administrator, bind the expected subject and load the MongoDB editor view.
pub(super) async fn read_settings(
    State(app): State<App>,
    h: HeaderMap,
) -> Result<Json<OfficialLeaderboardSettings>> {
    let (_, actor) = permissions::administrator(&app, &h, &Method::GET).await?;
    auth::expected_subject(&h, Some(&actor.user.subject), false, true)?;
    Ok(Json(settings(&app.store).await?))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/leaderboard/settings",
    operation_id = "updateOfficialLeaderboardSettings",
    security(("BrowserSession" = [])),
    request_body = OfficialLeaderboardUpdate,
    responses((status = 200, body = OfficialLeaderboardSettings, description = "Saved official accounts and requested a leaderboard refresh."), (status=400, description="Invalid or duplicate account"), (status=409, description="Account or settings changed"))
)]
// verus-boundary 55cd5213eed97b5c8d72d64b75b21bebd1fea80db1aa0c36fce07159757e2d44 Bind the browser administrator, apply current_revision, selectable_author and next_revision, then persist with MongoDB CAS and notify the stats feed.
pub(super) async fn update_settings(
    State(app): State<App>,
    h: HeaderMap,
    Json(change): Json<OfficialLeaderboardUpdate>,
) -> Result<Json<OfficialLeaderboardSettings>> {
    let (_, actor) = permissions::administrator(&app, &h, &Method::PUT).await?;
    auth::expected_subject(&h, Some(&actor.user.subject), false, true)?;
    let mut current = settings(&app.store).await?;
    if !permissions::decision::current_revision(current.revision, change.revision) {
        return Err(CONFLICT);
    }
    let known = current
        .candidates
        .iter()
        .map(|author| author.github_id.as_str())
        .chain(current.official_ids.iter().map(String::as_str))
        .collect();
    validate_selection(&change.official_ids, &known)?;
    current.revision = permissions::decision::next_revision(current.revision).ok_or(BAD_DATA)?;
    current.official_ids = change.official_ids;
    let value = doc! {
        "_id": LEADERBOARD_SETTINGS_ID, "revision": current.revision,
        "officialIds": &current.official_ids, "updatedBy": actor.user.subject,
        "updatedAt": DateTime::now(),
    };
    save_revision(
        &app,
        "settings",
        LEADERBOARD_SETTINGS_ID,
        change.revision,
        value,
    )
    .await?;
    Ok(Json(current))
}

// verus-boundary d45fd3213baee083f5b5a7ee6044a00a1fa95e1b7dc2e492a5d41d09502da11e Apply MongoDB insert or revision CAS and notify the Redis or Kameo honors feed after confirmation.
async fn save_revision(
    app: &App,
    collection: &str,
    id: &str,
    revision: i64,
    value: mongodb::bson::Document,
) -> Result<()> {
    let collection = app.store.durable_collection(collection);
    if revision == 0 {
        if let Err(error) = collection.insert_one(value).await {
            if store::duplicate_key(&error) {
                return Err(CONFLICT);
            }
            return Err(error.into());
        }
    } else if collection
        .replace_one(doc! {"_id": id, "revision": revision}, value)
        .await?
        .matched_count
        == 0
    {
        return Err(CONFLICT);
    }
    if app.public_stats.enabled() {
        app.public_stats
            .changed(crate::stats_redis::FeedKind::Honors)
            .await;
    } else {
        let _ = app.leaderboard.tell(HonorsChanged).await;
    }
    Ok(())
}

// verus-boundary f93e8d83f0b38dbacc0ea5bbd53c228c23930a6a4e4899eb9f93dc3102b42d4a Check the verified browser session and MongoDB binding, project BSON and apply current_revision and next_revision before saving.
async fn participation(
    app: &App,
    h: &HeaderMap,
    change: Option<Participation>,
) -> Result<Json<Participation>> {
    let (browser, session) = auth::verified_browser_session(app, h)?;
    if change.is_some() {
        browser.origin(h)?;
    }
    if !h.contains_key("x-chrono-expected-subject") {
        return Err(ApiError(StatusCode::CONFLICT, "account_changed"));
    }
    let binding = app.github.binding(&session).await?.ok_or(BINDING_CHANGED)?;
    let id = &binding.github_id;
    let saved = app
        .store
        .durable_collection(PARTICIPATION)
        .find_one(doc! {"_id": id})
        .await?;
    let (mut participating, mut revision) = match saved {
        None => (true, 0),
        Some(row) => (
            row.get_bool("participating").map_err(|_| BAD_DATA)?,
            row.get_i64("revision").map_err(|_| BAD_DATA)?,
        ),
    };
    if app.github.binding(&session).await?.as_ref() != Some(&binding) {
        return Err(BINDING_CHANGED);
    }
    if let Some(update) = change {
        if update.github_id != *id {
            return Err(BINDING_CHANGED);
        }
        if !permissions::decision::current_revision(revision, update.revision) {
            return Err(CONFLICT);
        }
        revision = permissions::decision::next_revision(revision).ok_or(BAD_DATA)?;
        participating = update.participating;
        let value = doc! {"_id": id, "participating": participating, "revision": revision};
        save_revision(app, PARTICIPATION, id, update.revision, value).await?;
    }
    Ok(Json(Participation {
        github_id: binding.github_id,
        participating,
        revision,
    }))
}

#[utoipa::path(get, path = "/api/v1/account/leaderboard", operation_id = "readMyLeaderboardPreference",
    security(("BrowserSession" = [])),
    responses((status = 200, body = Participation, description = "Participation for the bound GitHub account"),
        (status = 401, description = "Browser sign-in required"), (status = 409, description = "Missing or changed account binding")))]
// verus-boundary 8f6a46efe3d665d0ff321a015c20a7db22ff5c34ed1027c857d7b2656b41bdde Return the private Axum browser read with Cache-Control no-store.
pub(super) async fn read_participation(State(app): State<App>, h: HeaderMap) -> impl IntoResponse {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        participation(&app, &h, None).await,
    )
}

#[utoipa::path(put, path = "/api/v1/account/leaderboard", operation_id = "updateMyLeaderboardPreference",
    security(("BrowserSession" = [])), request_body = Participation,
    responses((status = 200, body = Participation, description = "Saved preference and requested a leaderboard refresh"),
        (status = 401, description = "Browser sign-in required"), (status = 403, description = "Origin mismatch"),
        (status = 409, description = "Account, binding or version changed")))]
// verus-boundary d74cb541d50c15f55f534b3bf34528f64c6f22469ee97e5e69379624b44a620b Deserialize the Axum preference request and apply the private response cache policy.
pub(super) async fn update_participation(
    State(app): State<App>,
    h: HeaderMap,
    Json(change): Json<Participation>,
) -> impl IntoResponse {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        participation(&app, &h, Some(change)).await,
    )
}

// verus-boundary 99496af323c9e0219ec8c3cbbc10f68c8ef640bff117045362bdf9177c71ed0a Register the browser settings endpoint on the Axum router.
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/api/v1/account/leaderboard",
            get(read_participation).put(update_participation),
        )
        .route(
            "/api/v1/admin/leaderboard/settings",
            get(read_settings).put(update_settings),
        )
}

pub(crate) struct HonorsChanged;

impl Message<HonorsChanged> for ContributorBoard {
    type Reply = ();

    // verus-boundary 8e849fc970d8f527b8161328e2a0a04fd7f4e2c6448a5fb1df711f71eb70b5d0 Refresh the Kameo snapshot after an honors notification and report source errors.
    async fn handle(&mut self, _: HonorsChanged, _: &mut Context<Self, ()>) {
        let at = DateTime::now();
        let mut job = crate::telemetry::job("contributors", "event");
        let result = self.source.load(at).await;
        job.finish(result.is_ok());
        match result {
            Ok(snapshot) => self.replace(snapshot),
            Err(error) => tracing::warn!(event = "honors_snapshot_refresh_failed", code = error.1),
        }
    }
}

impl RecentHighlight {
    // verus-boundary 3e1bef4888d78053dc25f76d6588696003af4ea2f9b496db2ad97dc72537384e Decode the receipt, title, account and date fields needed by the public highlight.
    fn from_row(row: &proofs::CatalogRow, receipt: &proofs::ProjectionReceipt) -> Result<Self> {
        let title = |locale| {
            proofs::projected_title(&row.problem, locale)
                .or_else(|| {
                    (locale == "en")
                        .then(|| row.problem.get_str("title").ok())
                        .flatten()
                })
                .and_then(crate::publishing::readable_plain)
                .map(str::to_owned)
        };
        Ok(Self {
            problem_id: row.problem_id().to_owned(),
            title_en: title("en"),
            title_zh: title("zh"),
            verdict: receipt.record.verdict,
            classification: proofs::projected_category(&row.problem),
            verified_at: proofs::verified_at(receipt.id),
            proof_sha: receipt.record.proof_sha.clone(),
            pull_request_number: receipt.pull_request_number().to_owned(),
            author: receipt.author().ok_or(BAD_DATA)?.clone(),
        })
    }

    // verus-boundary b7972cd307c03d2f7b635a5e037ed0f5e52b113cf17eb8acf149523e4e51a7e7 Copy the public problem fields from a highlight into the representative solution wire shape.
    fn representative(&self) -> RepresentativeSolution {
        RepresentativeSolution {
            problem_id: self.problem_id.clone(),
            verdict: self.verdict,
            title_en: self.title_en.clone(),
            title_zh: self.title_zh.clone(),
            verified_at: Some(self.verified_at.clone()),
        }
    }
}

#[derive(Default)]
struct AuthorRanking {
    totals: proofs::ProofHonorsTotals,
    login_receipt: Option<Arc<proofs::ProjectionReceipt>>,
    overall: Option<RepresentativeSolution>,
    formalization: Option<RepresentativeSolution>,
    open_resolution: Option<RepresentativeSolution>,
}

// verus-boundary 5f9b4cff7242a5aeb38e2d75d6057e0c1f161adfab2ee9de0a8737fcfdfe7da3 Project proof receipts into both views using community_author on personal opt-outs and a separate official ID lookup before truncation.
fn rank(
    mut rows: Vec<proofs::CatalogRow>,
    official_ids: &HashSet<String>,
    opted_out: &HashSet<String>,
) -> Result<Rankings> {
    rows.retain(|row| row.accepted.is_some());
    rows.sort_unstable_by(|a, b| {
        let date =
            |row: &proofs::CatalogRow| row.accepted.as_ref().map(|receipt| receipt.id.timestamp());
        crate::catalog_policy::portal::highlight_order(
            date(a).cmp(&date(b)),
            a.problem_id().cmp(b.problem_id()),
        )
    });

    let mut authors: HashMap<u64, AuthorRanking> = HashMap::new();
    let mut recent = Vec::with_capacity(3);
    let mut total = proofs::ProofHonorsTotals::default();
    for row in rows {
        let receipt = row.accepted.as_ref().ok_or(BAD_DATA)?;
        let highlight = RecentHighlight::from_row(&row, receipt)?;
        let id = highlight.author.github_id.parse().map_err(|_| BAD_DATA)?;
        let community = crate::catalog_policy::portal::community_author(
            opted_out.contains(&highlight.author.github_id),
        );
        let author = authors.entry(id).or_default();
        author.totals = author
            .totals
            .with_receipt(highlight.classification, highlight.verdict)
            .ok_or(BAD_DATA)?;
        if community {
            total = total
                .with_receipt(highlight.classification, highlight.verdict)
                .ok_or(BAD_DATA)?;
        }
        if author
            .login_receipt
            .as_ref()
            .is_none_or(|last| last.login_order() < receipt.login_order())
        {
            author.login_receipt = Some(receipt.clone());
        }
        let selected = crate::catalog_policy::portal::representatives(
            highlight.classification.category,
            author.overall.is_some(),
            author.formalization.is_some(),
            author.open_resolution.is_some(),
        );
        if selected.overall {
            author.overall = Some(highlight.representative());
        }
        if selected.formalization {
            author.formalization = Some(highlight.representative());
        }
        if selected.open_resolution {
            author.open_resolution = Some(highlight.representative());
        }
        if community && crate::catalog_policy::portal::include_highlight(recent.len()) {
            recent.push(highlight);
        }
    }
    if !total.consistent() {
        return Err(BAD_DATA);
    }
    let mut rankings = Rankings {
        totals: Some(LeaderboardTotals {
            discoverers: 0,
            accepted_solutions: total.accepted_solutions,
            formalizations: total.formalizations,
            open_resolutions: total.open_resolutions,
            uncategorized: total.uncategorized,
            other_source_forms: total.other_source_forms,
        }),
        recent_highlights: Some(recent),
        ..Default::default()
    };
    for (id, author) in authors {
        let github_id = id.to_string();
        let login = author
            .login_receipt
            .as_deref()
            .and_then(proofs::ProjectionReceipt::author)
            .ok_or(BAD_DATA)?
            .login
            .clone();
        let formalizations = author.totals.formalizations as i64;
        let open_resolutions = author.totals.open_resolutions as i64;
        let entry = LeaderboardEntry {
            github_id,
            login,
            accepted_solutions: author.totals.accepted_solutions as i64,
            formalizations,
            open_resolutions,
            other_source_forms: author.totals.other_source_forms,
            representative: author.overall,
        };
        if official_ids.contains(&entry.github_id) {
            rankings.official_entries.push(entry.clone());
        }
        if !crate::catalog_policy::portal::community_author(opted_out.contains(&entry.github_id)) {
            continue;
        }
        rankings.totals.as_mut().ok_or(BAD_DATA)?.discoverers += 1;
        if let Some(representative) = author.formalization {
            rankings.formalizations.push(CategoryEntry {
                github_id: entry.github_id.clone(),
                login: entry.login.clone(),
                count: formalizations,
                representative: Some(representative),
            });
        }
        if let Some(representative) = author.open_resolution {
            rankings.open_resolutions.push(CategoryEntry {
                github_id: entry.github_id.clone(),
                login: entry.login.clone(),
                count: open_resolutions,
                representative: Some(representative),
            });
        }
        rankings.entries.push(entry);
    }
    let compare = |a: i64, a_id: &str, b: i64, b_id: &str| {
        crate::catalog_policy::portal::contributor_order(
            a,
            b,
            a_id.len(),
            b_id.len(),
            a_id.cmp(b_id),
        )
    };
    rankings.entries.sort_unstable_by(|a, b| {
        compare(
            a.accepted_solutions,
            &a.github_id,
            b.accepted_solutions,
            &b.github_id,
        )
    });
    crate::catalog_policy::portal::top_contributors(&mut rankings.entries);
    rankings.official_entries.sort_unstable_by(|a, b| {
        compare(
            a.accepted_solutions,
            &a.github_id,
            b.accepted_solutions,
            &b.github_id,
        )
    });
    for entries in [&mut rankings.formalizations, &mut rankings.open_resolutions] {
        entries.sort_unstable_by(|a, b| compare(a.count, &a.github_id, b.count, &b.github_id));
        crate::catalog_policy::portal::top_contributors(entries);
    }
    Ok(rankings)
}

/// Rank public proof contributors by first accepted solutions, refreshed in ten-minute UTC windows.
#[utoipa::path(get, path = "/api/v1/leaderboard", operation_id = "getContributorLeaderboard",
    responses((status = 200, description = "Independent top 100 community contributors per category by positive count, plus the overall top 100. Configured official accounts are returned separately. Ties are ordered by ascending numeric GitHub ID.", body = Leaderboard),
        (status = 503, description = "The first successful snapshot is not yet available")))]
// verus-boundary d1380d41f264dbeb0c446a8376c560c4f8da52bbccc089e302550720a435b50f Serve the latest serialized leaderboard with its JSON content type.
pub(super) async fn read(State(app): State<App>) -> Result<impl IntoResponse> {
    let snapshot = app.leaderboard_feed.snapshot().ok_or(BAD_DATA)?;
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        snapshot,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_duplicate_and_unrecognized_official_ids() {
        let known = HashSet::from(["42", "9007199254740993"]);
        for bad in [
            vec!["42", "42"],
            vec!["0"],
            vec!["01"],
            vec!["-1"],
            vec!["9"],
        ] {
            assert!(validate_selection(
                &bad.into_iter().map(str::to_owned).collect::<Vec<_>>(),
                &known
            )
            .is_err());
        }
        assert!(validate_selection(&["9007199254740993".into()], &known).is_ok());
        assert!(validate_selection(&[], &known).is_ok());
    }
}
