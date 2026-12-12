//! Read-only dispatch observation. Only the current owner reports worker load.
use super::*;
use crate::publication_policy::assignment::{dispatch_offset, DISPATCH_PAGE_SIZE};
use mongodb::bson::{Bson, DateTime};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Filters {
    page: Option<u32>,
}

#[derive(Deserialize)]
struct Count {
    n: i64,
}

#[derive(Deserialize)]
struct Active {
    agents: i64,
    tasks: i64,
}

#[derive(Deserialize)]
struct Snapshot {
    observed: DateTime,
    active: Vec<Active>,
    invitations: Vec<Count>,
    expired: Vec<Count>,
    tasks: Vec<Task>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Task {
    round_id: String,
    title: String,
    status: String,
    issued_at: Option<String>,
    expires_at: String,
}

// verus-boundary bd8ff0cb0e7d368708b9ca9d55d8469903978396b9e77db9be93bab844fb9f95 Aggregates the stored ticket fields using the MongoDB report deadline clock and the reviewable phases, projecting only anonymous task details.
async fn tickets(a: &App, skip: i64) -> Result<Snapshot> {
    let mut live = doc! {
        "status":{"$in":community::REVIEWABLE.to_vec()},
        "$expr":{"$gt":["$tickets.expiresAt","$$NOW"]},
    };
    let mut invited = live.clone();
    invited.insert("tickets.claimed", doc! {"$ne":true});
    live.insert("tickets.claimed", true);
    // A closed round can still hold an overdue ticket awaiting its atomic debit.
    collection(a)
        .await?
        .aggregate([
            doc! {"$match":{"tickets.expiresAt":{"$type":"date"}}},
            doc! {"$project":{"status":1,"title":1,"tickets.account":1,
                "tickets.claimed":1,"tickets.issuedAt":1,"tickets.expiresAt":1}},
            doc! {"$unwind":{"path":"$tickets","includeArrayIndex":"position"}},
            doc! {"$facet":{
                "active":[
                    {"$match":&live},
                    {"$group":{"_id":"$tickets.account","n":{"$sum":1_i64}}},
                    {"$group":{"_id":Bson::Null,"agents":{"$sum":1_i64},"tasks":{"$sum":"$n"}}},
                ],
                "invitations":[{"$match":invited},{"$count":"n"}],
                "expired":[{"$match":{"$expr":{"$lte":["$tickets.expiresAt","$$NOW"]}}},{"$count":"n"}],
                "tasks":[
                    {"$match":live},
                    {"$sort":{"tickets.expiresAt":1,"_id":1,"position":1}},
                    {"$skip":skip},{"$limit":DISPATCH_PAGE_SIZE},
                    {"$project":{"_id":0,"roundId":{"$toString":"$_id"},"title":1,"status":1,
                        "issuedAt":{"$toString":"$tickets.issuedAt"},
                        "expiresAt":{"$toString":"$tickets.expiresAt"}}},
                ],
            }},
            doc! {"$set":{"observed":"$$NOW"}},
        ])
        .max_time(Duration::from_secs(10))
        .with_type::<Snapshot>()
        .await?
        .try_next()
        .await?
        .ok_or(DATA)
}

#[utoipa::path(get,path="/api/v1/admin/papers/dispatch",operation_id="readAdminPaperDispatch",
    params(("page"=Option<u32>,Query,description="One-based page in earliest-deadline order. Defaults to 1.")),
    security(("BrowserSession"=[])),
    responses((status=200,description="Administrator subject, actor state and load, observedAt, global distinct activeAgents, activeTasks, legacyInvitations and expiredTickets awaiting collection. page and pageSize describe up to 20 claimed live tasks with roundId, title, status, nullable issuedAt and expiresAt."),
    (status=400,description="Invalid page"),(status=401,description="Login required"),(status=403,description="Current deployment administrator required"),(status=409,description="Browser account changed"),(status=503,description="Dispatch observation unavailable")))]
// verus-boundary 4ca57f038a9920772fd842da6d07422a8637e9bacdaea5b833af50049139e94a Checks the browser administrator and combines the dispatch owner reply with the verified page of MongoDB ticket counts and anonymous tasks.
pub(super) async fn read(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<Filters>,
) -> Result<Json<Value>> {
    let subject = settings::administrator(&a, &h, &Method::GET).await?;
    let page = q.page.unwrap_or(1);
    let skip = dispatch_offset(page).ok_or(BAD)?;
    let (actor, snapshot) =
        tokio::try_join!(crate::paper_dispatch::snapshot(&a), tickets(&a, skip))?;
    let active = snapshot.active.first();
    Ok(Json(json!({
        "subject":subject,"actor":actor,
        "observedAt":snapshot.observed.try_to_rfc3339_string().map_err(|_|DATA)?,
        "activeAgents":active.map_or(0, |c| c.agents),
        "activeTasks":active.map_or(0, |c| c.tasks),
        "legacyInvitations":snapshot.invitations.first().map_or(0, |c| c.n),
        "expiredTickets":snapshot.expired.first().map_or(0, |c| c.n),
        "page":page,"pageSize":DISPATCH_PAGE_SIZE,"tasks":snapshot.tasks,
    })))
}
