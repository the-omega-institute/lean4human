//! One durable winner per paper decision. Ballots and materialization keep their existing receipts.
use super::*;
use chrono_kameo_es::{Aggregate, CommandError, Entity, Journal, StoreResult};
use kameo::{
    actor::WeakActorRef,
    message::{Context, Message},
    Actor,
};
use std::sync::Mutex;

const DOWN: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_decision_unavailable",
);
#[derive(Default, Serialize, Deserialize)]
struct Selection {
    winner: Option<ObjectId>,
}
#[derive(Serialize, Deserialize)]
enum Event {
    WinnerSelected { version: ObjectId },
}

impl Aggregate for Selection {
    type Event = Event;
    fn apply(&mut self, event: Event) -> StoreResult<()> {
        let Event::WinnerSelected { version } = event;
        let selected = publication_policy::paper_selection(self.winner, Some(version))
            .map_err(|_| "paper decision already closed")?;
        self.winner = Some(selected);
        Ok(())
    }
}

#[derive(Actor)]
struct Decision {
    state: Entity<Selection>,
}
// None reads the authoritative decision through the durable entity's replay-on-rejection path.
struct Choose(Option<ObjectId>);
impl Message<Choose> for Decision {
    type Reply = Result<Option<ObjectId>>;
    async fn handle(&mut self, cmd: Choose, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        match self
            .state
            .execute(|state| {
                publication_policy::paper_selection(state.winner, cmd.0)
                    .map(|version| Event::WinnerSelected { version })
            })
            .await
        {
            Ok(_) => Ok(cmd.0),
            Err(CommandError::Rejected(winner)) => Ok(winner),
            Err(CommandError::Unavailable(_)) => Err(DOWN),
        }
    }
}

#[derive(Default)]
pub(crate) struct Decisions(Mutex<HashMap<String, WeakActorRef<Decision>>>);
impl Decisions {
    async fn choose(
        &self,
        db: &mongodb::Database,
        slot: &str,
        candidate: Option<ObjectId>,
    ) -> Result<Option<ObjectId>> {
        let actor = {
            let mut actors = self.0.lock().map_err(|_| DOWN)?;
            if let Some(actor) = actors.get(slot).and_then(WeakActorRef::upgrade) {
                actor
            } else {
                actors.retain(|_, actor| actor.upgrade().is_some());
                let journal =
                    Journal::mongo(db, &format!("paper-decision/{slot}")).map_err(|_| DOWN)?;
                let actor = Decision::spawn(Decision {
                    state: Entity::open(journal, false),
                });
                actors.insert(slot.to_owned(), actor.downgrade());
                actor
            }
        };
        actor.ask(Choose(candidate)).await.map_err(|_| DOWN)
    }
}

pub(super) async fn winner(a: &App, slot: &str) -> Result<Option<ObjectId>> {
    a.paper_decisions.choose(&a.store.db, slot, None).await
}

pub(super) async fn owns(a: &App, row: &Document) -> Result<bool> {
    let Ok(slot) = row.get_str("decisionSlot") else {
        return Ok(false);
    };
    Ok(winner(a, slot).await? == Some(row.get_object_id("_id").map_err(|_| DATA)?))
}

pub(super) async fn apply(a: &App, id: ObjectId) -> Result<()> {
    let rounds = collection(a).await?;
    let Some(row) = rounds
        .find_one(doc! {"_id":id,"decisionSlot":{"$exists":true}})
        .projection(doc!{"status":1,"decisionSlot":1,"decisionWork":1,"qualifiedCredits":1,"approvals":1,"approvalThreshold":1})
        .await?
    else {
        return Ok(());
    };
    let slot = row.get_str("decisionSlot").map_err(|_| DATA)?;
    let recorded_work = row.get_str("decisionWork").ok();
    let work = recorded_work.unwrap_or("admit");
    let state = row.get_str("status").map_err(|_| DATA)?;
    let mut key = doc! {"_id":id,"status":state};
    if let Some(recorded) = recorded_work {
        key.insert("decisionWork", recorded);
    } else {
        if !community::REVIEWABLE.contains(&state) {
            return Ok(());
        }
        key.insert("decisionWork", doc! {"$exists":false});
    }
    if work == "sweep" {
        // A late admission has its own durable check. Each update touches only this decision slot.
        if winner(a, slot).await? != Some(id) {
            return Err(DATA);
        }
        rounds.update_many(doc!{"decisionSlot":slot,"_id":{"$ne":id},"status":{"$in":community::REVIEWABLE.to_vec()},"decisionWork":{"$ne":"select"}},
            doc!{"$set":{"status":"superseded","active":false},"$pull":{"tickets":community::cancellable_tickets(mongodb::bson::DateTime::now())},"$push":{"milestones":milestone("superseded")},"$unset":{"decisionWork":""},"$inc":{"reviewRevision":1_i64}}).await?;
        rounds
            .update_one(key, doc! {"$unset":{"decisionWork":""}})
            .await?;
        return Ok(());
    }
    if !community::REVIEWABLE.contains(&state) {
        rounds
            .update_one(key, doc! {"$unset":{"decisionWork":""}})
            .await?;
        return Ok(());
    }
    let selected = match work {
        "admit" => winner(a, slot).await?,
        "select" => {
            if usize::try_from(row.get_i32("approvals").map_err(|_| DATA)?).ok()
                != Some(community::threshold(&row)?)
            {
                return Err(DATA);
            }
            a.paper_decisions
                .choose(&a.store.db, slot, Some(id))
                .await?
        }
        _ => return Err(DATA),
    };
    let mut update = doc! {"$unset":{"decisionWork":""}};
    let changed_to = match selected {
        Some(chosen) if chosen == id && work == "select" => {
            update = doc! {"$set":{"status":"verified","active":true,"credits":row.get_array("qualifiedCredits").map_err(|_|DATA)?,"decisionWork":"sweep"},"$unset":{"qualifiedCredits":""},"$inc":{"reviewRevision":1_i64}};
            Some("verified")
        }
        Some(chosen) if chosen != id => {
            update = doc! {"$set":{"status":"superseded","active":false},"$pull":{"tickets":community::cancellable_tickets(mongodb::bson::DateTime::now())},"$unset":{"qualifiedCredits":"","decisionWork":""},"$inc":{"reviewRevision":1_i64}};
            Some("superseded")
        }
        None if recorded_work.is_none() => return Ok(()),
        None if work == "admit" => None,
        _ => return Err(DATA),
    };
    if let Some(status) = changed_to {
        update.insert("$push", doc! {"milestones":milestone(status)});
    }
    if rounds.update_one(key, update).await?.modified_count == 1 {
        if let Some(status) = changed_to {
            summer::tracing::info!(event="paper_review_state",round_id=%id,status,approvals=row.get_i32("approvals").map_err(|_|DATA)?,threshold=community::threshold(&row)?);
        }
    }
    Ok(())
}

pub(super) async fn recover(a: &App) -> Result<()> {
    let mut work = collection(a)
        .await?
        .find(doc! {"decisionWork":{"$in":["admit","select","sweep"]}})
        .projection(doc! {"_id":1})
        .await?;
    while let Some(row) = work.try_next().await? {
        let id = row.get_object_id("_id").map_err(|_| DATA)?;
        if let Err(error) = apply(a, id).await {
            summer::tracing::warn!(event="paper_decision_recovery_failed",round_id=%id,code=error.1);
        }
    }
    Ok(())
}
