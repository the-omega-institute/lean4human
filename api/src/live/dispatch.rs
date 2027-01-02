//! Authenticated v2 research delivery. Only the authenticated actor reports research presence.
use super::{
    binding::Binding,
    ledger::{self, Candidate, Delivery},
    *,
};
use futures_util::{stream::SplitSink, StreamExt};
use kameo::prelude::{Actor, ActorRef, Context, Spawn};
use serde_json::Value;
use std::{collections::HashMap, convert::Infallible};

type Writer = SplitSink<WebSocket, Message>;

pub(super) const TASKS: [&str; 4] = ["review", "revision", "discovery", "proof"];

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Command {
    #[serde(rename = "type")]
    action: String,
    request_id: String,
    version: Option<u32>,
    client_version: Option<String>,
    session: Option<String>,
    family: Option<String>,
    tasks: Option<Vec<String>>,
    delivery_id: Option<String>,
}

// verus-boundary 89e974f088d7ec64d812d67206d3f70fcf051f64e876087d766e9381403c7e38 Decode a canonical numeric release triple and forward it to watcher_reviews_trees.
fn watcher_trees(version: &str) -> Option<bool> {
    let mut parts = version.split('.');
    let mut number = || parts.next()?.parse::<u32>().ok();
    let (major, minor, patch) = (number()?, number()?, number()?);
    (format!("{major}.{minor}.{patch}") == version)
        .then(|| crate::publication_policy::paper_tree::watcher_reviews_trees(major, minor, patch))
}

// verus-boundary 5aefaad80ab97056d3aba7692ade5eccb0e11d5a82b4bf89233a21e56db90c76 Decode the bounded v2 JSON command, UUID and request fields.
fn parse(text: &str) -> Result<Command, &'static str> {
    let cmd: Command = serde_json::from_str(text).map_err(|_| "invalid_request")?;
    if cmd.request_id.is_empty()
        || cmd.request_id.len() > 64
        || !cmd
            .request_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err("invalid_request");
    }
    if cmd.action == "subscribe" {
        if cmd.version != Some(2) {
            return Err("unsupported_version");
        }
        let tasks = cmd.tasks.as_deref().ok_or("invalid_request")?;
        if tasks.is_empty()
            || tasks.len() > TASKS.len()
            || !tasks
                .iter()
                .enumerate()
                .all(|(i, t)| TASKS.contains(&t.as_str()) && !tasks[..i].contains(t))
            || cmd.session.is_none()
            || cmd.family.is_none()
            || cmd
                .client_version
                .as_deref()
                .is_some_and(|v| watcher_trees(v).is_none())
            || cmd.delivery_id.is_some()
        {
            return Err("invalid_request");
        }
    } else {
        if cmd.version.is_some()
            || cmd.client_version.is_some()
            || cmd.session.is_some()
            || cmd.family.is_some()
            || cmd.tasks.is_some()
        {
            return Err("invalid_request");
        }
        match (cmd.action.as_str(), cmd.delivery_id.as_deref()) {
            ("status" | "next", None) => (),
            ("accept" | "skip" | "complete" | "received", Some(id))
                if Uuid::parse_str(id)
                    .is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == id) => {}
            _ => return Err("invalid_request"),
        }
    }
    Ok(cmd)
}

type Outcome<T> = Result<T, &'static str>;

// verus-boundary 8a471161824631b0ea3dec15052a5625f50f569e505876fed4d2106bb9f05291 Map the paper_source decision to MongoDB review hints or revision rows for the ledger.
async fn choices(
    app: &App,
    account: &str,
    tasks: &[String],
    snapshot: &Value,
    trees: bool,
) -> Outcome<(Vec<Candidate>, HashMap<String, i32>)> {
    if snapshot["type"] != "research" {
        return Err("unavailable");
    }
    use crate::runtime_policy::{paper_source, PaperSource};
    let pending = snapshot["papers"].as_array().is_some_and(|r| !r.is_empty());
    let mut items = Vec::new();
    let mut confirmed = HashMap::new();
    for task in tasks {
        match paper_source(task == "review", task == "revision", pending) {
            Some(PaperSource::Review) => {
                for (id, status) in crate::papers::assignment_io::review_hints(app, account, trees)
                    .await
                    .map_err(|_| "unavailable")?
                {
                    items.push(Candidate {
                        task: task.clone(),
                        event_id: format!("review:{id}:{status}"),
                        id,
                    });
                }
            }
            Some(PaperSource::Revision) => {
                for row in snapshot["revisions"].as_array().ok_or("unavailable")? {
                    let id = row["id"].as_str().ok_or("unavailable")?.to_string();
                    let count = row["confirmed"].as_u64().ok_or("unavailable")?;
                    confirmed.insert(id.clone(), i32::try_from(count).map_err(|_| "unavailable")?);
                    items.push(Candidate {
                        task: task.clone(),
                        event_id: format!("revision:{id}"),
                        id,
                    });
                }
            }
            None => (),
        }
    }
    Ok((items, confirmed))
}

struct Session {
    app: App,
    identity: Binding,
    route: ledger::Route,
    observer: Observer,
    tasks: Vec<String>,
    snapshot: Option<Value>,
    pending: Option<Delivery>,
    idle: bool,
    tracker: observation::Tracker,
}

impl Session {
    // verus-boundary 1affddfb632d3ec991e4c91dba82720da5895be16853e5753237139dc80459fb Forward the authenticated subscription and current delivery to the Redis observation adapter.
    async fn observe(&self, mode: &str) {
        self.tracker
            .write(&self.identity, &self.tasks, self.pending.as_ref(), mode)
            .await;
    }

    // verus-boundary 2e3e2d321889116a77fb11d294c38ae8aa94d3d0034e651c30c5256f27d10658 Forward current filtered candidates and verified binding to the durable offer coordinator.
    async fn next(&mut self) -> Outcome<Option<Delivery>> {
        let account = &self.identity.account;
        let (items, confirmed) = if let Some(frame) = &self.snapshot {
            choices(
                &self.app,
                account,
                &self.tasks,
                frame,
                self.tracker
                    .client_version
                    .as_deref()
                    .and_then(watcher_trees)
                    .unwrap_or(false),
            )
            .await?
        } else {
            return Err("unavailable");
        };
        if !self.identity.valid().await.ok_or("unavailable")? {
            return Err("superseded");
        }
        // Only used if the ledger returns no delivery. A non-empty eligible
        // set can still be exhausted by this account's history.
        self.tracker.reason = if let Some(frame) = &self.snapshot {
            waiting_reason(&self.tasks, frame, &items)
        } else {
            "unknown"
        };
        coordinator::offer(&self.app, &self.route, items, confirmed)
            .await
            .map_err(|_| "unavailable")
    }

    // verus-boundary 10c570c8e19a02604e930e0b1b155a1c36a11f17ab795d3ae13223ee2ec1b89e Forward the authenticated route and its actual pending state to the Redis observer.
    async fn presence(&mut self, session: Uuid, family: &str, working: bool) -> Outcome<()> {
        if self.observer.declare(session, family, working).await {
            Ok(())
        } else {
            Err("invalid_request")
        }
    }

    // verus-boundary 45e20b596384f5b0d01e2517e1b4d7142497f562f3a2ec238286f7be7f7c95bf Route v2 commands to the MongoDB ledger and encode subscription and status receipts.
    async fn command(&mut self, c: Command) -> Outcome<(Value, bool)> {
        let id = c.request_id;
        let action = c.action;
        if action == "subscribe" {
            let tasks = c.tasks.ok_or("invalid_request")?;
            let session = c.session.ok_or("invalid_request")?;
            let uuid = Uuid::parse_str(&session).map_err(|_| "invalid_request")?;
            if uuid.to_string() != session || uuid != self.identity.session {
                return Err("invalid_request");
            }
            if self.tasks.is_empty() {
                ledger::bind(&self.app, &self.route)
                    .await
                    .map_err(|_| "unavailable")?;
            }
            let current = ledger::current(&self.app, &self.route)
                .await
                .map_err(|_| "unavailable")?;
            if current
                .as_ref()
                .is_some_and(|d| !tasks.contains(&d.candidate.task))
            {
                return Err("subscription_conflict");
            }
            self.presence(
                self.identity.presence_id,
                &c.family.ok_or("invalid_request")?,
                current.is_some(),
            )
            .await?;
            self.pending = current;
            self.tasks = tasks;
            self.tracker.client_version = c.client_version;
            self.tracker.reason = "unknown";
            return Ok((
                json!({"type":"ready","requestId":id,"version":2,"session":session,"tasks":self.tasks}),
                true,
            ));
        }
        if self.tasks.is_empty() {
            return Err("invalid_request");
        }
        let delivery = match action.as_str() {
            "status" => ledger::current(&self.app, &self.route)
                .await
                .map_err(|_| "unavailable")?,
            "next" => self.next().await?,
            _ => Some(
                ledger::apply(
                    &self.app,
                    &self.route,
                    &id,
                    c.delivery_id.as_deref().ok_or("invalid_request")?,
                    &action,
                )
                .await
                .map_err(|_| "unavailable")??,
            ),
        };
        // A replay may refer to the preceding delivery. Never install that old receipt as current.
        self.pending = if matches!(action.as_str(), "status" | "next") {
            delivery.clone()
        } else {
            ledger::current(&self.app, &self.route)
                .await
                .map_err(|_| "unavailable")?
        };
        let advance = matches!(action.as_str(), "skip" | "complete") && self.pending.is_none();
        Ok((
            json!({"type":"receipt","requestId":id,"action":action,"delivery":delivery}),
            advance,
        ))
    }

    // verus-boundary 42295edfff5494a11de104941282a8b6559bd2c3800a8daad9835b8d7716df11 Check the Redis connection generation before sending a bounded JSON reply over Axum.
    async fn send(&self, socket: &mut Writer, msg: Value) -> Option<()> {
        let active = self.identity.valid().await?;
        let reply = if active {
            msg
        } else {
            json!({"type":"error","requestId":null,"code":"superseded"})
        };
        let text = reply.to_string();
        if text.len() > 1024 {
            return None;
        }
        #[cfg(all(test, feature = "dispatch-load"))]
        let _send = (reply["type"] == "offer").then(|| coordinator::sample::start("ws_send"));
        time::timeout(
            Duration::from_secs(10),
            socket.send(Message::Text(text.into())),
        )
        .await
        .ok()?
        .ok()?;
        active.then_some(())
    }

    // verus-boundary cea42b5db428096d53d8dd83920229d8bfdaf6cafbb924fc5906f1a59bce8930 Send the MongoDB offer or idle frame, recording the same observed decision in Redis.
    async fn push(&mut self, socket: &mut Writer, force: bool) -> Option<()> {
        if self.tasks.is_empty() || (self.snapshot.is_none() && self.pending.is_none()) {
            return Some(());
        }
        if self.pending.is_none() {
            match self.next().await {
                Ok(delivery) => self.pending = delivery,
                Err(code) => {
                    self.observe("unavailable").await;
                    self.send(socket, json!({"type":"error","requestId":null,"code":code}))
                        .await?;
                    // With no new snapshot the next wakeup could be hours away.
                    // Reconnect and recover the ledger after a failed offer.
                    return None;
                }
            }
        }
        self.observe("decision").await;
        if let Some(d) = &self.pending {
            if !self.tasks.contains(&d.candidate.task) {
                return self
                    .send(
                        socket,
                        json!({"type":"error","requestId":null,"code":"subscription_conflict"}),
                    )
                    .await;
            }
            self.send(socket, json!({"type":"offer","delivery":d}))
                .await?;
        } else if !self.idle || force {
            self.send(socket, json!({"type":"idle"})).await?;
        }
        self.idle = self.pending.is_none();
        Some(())
    }
}

// verus-boundary 217e072ace91cb7f6c1d19218e0877c65848fc736a30224413cd1f6a362c1bb8 Decode candidate availability from the shared frame and encode the verified research_wait outcome.
fn waiting_reason(tasks: &[String], frame: &Value, choices: &[Candidate]) -> &'static str {
    use crate::runtime_policy::{research_wait, ResearchWait};
    let has = |name: &str| frame[name].as_array().is_some_and(|rows| !rows.is_empty());
    match research_wait(
        !choices.is_empty(),
        tasks.iter().any(|t| t == "review") && has("papers"),
        has("papers") || has("revisions"),
    ) {
        ResearchWait::Recent => "recent",
        ResearchWait::Ineligible => "ineligible",
        ResearchWait::NotSubscribed => "not_subscribed",
        ResearchWait::Empty => "no_candidates",
    }
}

// One local mailbox owns the only writer for this socket. The remote
// scheduler returns its choice to this mailbox through the original ask.
struct Connection {
    session: Session,
    writer: Writer,
    awaiting: bool,
    ping_delivery: Option<String>,
    refill: Option<time::Instant>,
}

enum Input {
    Peer(Option<Message>),
    Snapshot(Utf8Bytes),
    Seats,
    Released,
    Tick,
    Refill,
}

impl Actor for Connection {
    type Args = Self;
    type Error = Infallible;

    // verus-boundary 8ff0375d7b14bf6cb78448852c85cd84e8e97a952a18fa3c271e58dfcbab6bf5 Initialize the local Kameo mailbox with the only sink for this socket.
    async fn on_start(args: Self, _: ActorRef<Self>) -> Result<Self, Infallible> {
        Ok(args)
    }

    // verus-boundary 040ec3dd6824097ca37bd3a36c02f09afd1c88aa67ed754172a953debc98f97e Release this generation and the socket owner's Redis presence on Kameo shutdown.
    async fn on_stop(
        &mut self,
        _: kameo::prelude::WeakActorRef<Self>,
        _: kameo::error::ActorStopReason,
    ) -> Result<(), Infallible> {
        self.session.identity.release().await;
        self.session.observer.write(ResearchLease::Release).await;
        Ok(())
    }
}

impl kameo::prelude::Message<Input> for Connection {
    type Reply = Result<Option<time::Instant>, ()>;

    // verus-boundary 20791b768f3a3961bbcddd365cab6812aa8475649e467ad00cc0f7e0bd46957d Return the Tokio refill deadline after this Kameo message completes.
    async fn handle(&mut self, input: Input, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        self.process(input).await.ok_or(())?;
        Ok(self.refill)
    }
}

impl Connection {
    // verus-boundary e9182e9fda5fcf8ae5330faaddb17c24bd9d037453d0bf35a96f1ada1445ed3f Drive WebSocket I/O, delivery-specific heartbeats and snapshot updates from the connection mailbox.
    async fn process(&mut self, input: Input) -> Option<()> {
        let s = &mut self.session;
        let socket = &mut self.writer;
        match input {
            Input::Refill => {
                self.refill = None;
                if s.pending.is_none() {
                    s.push(socket, true).await?;
                }
            }
            Input::Released | Input::Seats => {
                if self.refill.is_none()
                    && s.pending.is_none()
                    && s.tasks.iter().any(|task| match input {
                        Input::Released => task == "revision",
                        _ => task == "review",
                    })
                {
                    s.push(socket, false).await?;
                }
            }
            Input::Snapshot(frame) => {
                s.snapshot = serde_json::from_str(frame.as_str()).ok();
                if self.refill.is_none() && s.pending.is_none() {
                    s.push(socket, false).await?;
                }
            }
            Input::Peer(None) => {
                s.observe("timed_out").await;
                return None;
            }
            Input::Peer(Some(msg)) => match msg {
                Message::Pong(_) => {
                    if self.awaiting {
                        s.observer.write(ResearchLease::Renew).await;
                        if self.ping_delivery.as_ref() == s.pending.as_ref().map(|d| &d.delivery_id)
                        {
                            s.observe("pong").await;
                        }
                        self.awaiting = false;
                    }
                }
                Message::Close(_) => {
                    s.observe("disconnected").await;
                    return None;
                }
                Message::Ping(_) => (),
                Message::Text(text) => {
                    let request = serde_json::from_str::<Value>(&text).ok().and_then(|v| {
                        v["requestId"]
                            .as_str()
                            .filter(|s| s.len() <= 64)
                            .map(str::to_owned)
                    });
                    let result = if !s.identity.valid().await? {
                        Err("superseded")
                    } else {
                        match parse(&text) {
                            Ok(command) => s.command(command).await,
                            Err(code) => Err(code),
                        }
                    };
                    match result {
                        Ok((reply, advance)) => {
                            let subscribe = reply["type"] == "ready";
                            let next = reply["action"] == "next";
                            if !subscribe && reply["action"] != "status" {
                                if advance {
                                    s.tracker.reason = "unknown";
                                }
                                s.observe("decision").await;
                            }
                            s.send(socket, reply).await?;
                            if subscribe || next {
                                self.refill = None;
                                if subscribe {
                                    s.push(socket, true).await?;
                                }
                            } else if advance && self.refill.is_none() {
                                self.refill = Some(time::Instant::now() + Duration::from_secs(3));
                            }
                        }
                        Err(code) => {
                            if code == "unavailable" {
                                s.observe("unavailable").await;
                            }
                            s.send(
                                socket,
                                json!({"type":"error","requestId":request,"code":code}),
                            )
                            .await?;
                        }
                    }
                }
                _ => return None,
            },
            Input::Tick => {
                if self.awaiting {
                    s.observe("timed_out").await;
                    return None;
                }
                if s.tasks.is_empty() {
                    return None;
                }
                if !s.identity.valid().await? {
                    s.send(
                        socket,
                        json!({"type":"error","requestId":null,"code":"superseded"}),
                    )
                    .await?;
                    return None;
                }
                if s.pending
                    .as_ref()
                    .is_some_and(|d| d.expires_at <= crate::identity::now() as i64)
                {
                    s.pending = None;
                    s.push(socket, true).await?;
                }
                time::timeout(
                    Duration::from_secs(10),
                    socket.send(Message::Ping(Default::default())),
                )
                .await
                .ok()?
                .ok()?;
                self.ping_delivery = s.pending.as_ref().map(|d| d.delivery_id.clone());
                self.awaiting = true;
            }
        }
        if let Some((session, _, family)) = s.observer.current.as_ref() {
            let (session, family) = (*session, family.clone());
            s.presence(session, &family, s.pending.is_some())
                .await
                .ok()?;
        }
        Some(())
    }
}

// verus-boundary bf9df85e1344d9da46ea2d716d417cc09345bbdd24c73212d91eb713c2655d7f Pump Axum frames, Tokio timers and watch notifications to one Kameo mailbox and join it on shutdown.
pub(super) async fn serve(
    socket: WebSocket,
    mut updates: watch::Receiver<Publication>,
    mut seats: watch::Receiver<Vec<(i64, i32)>>,
    mut released: watch::Receiver<Vec<String>>,
    observer: Observer,
    app: App,
    identity: Binding,
) {
    let route = ledger::Route {
        account: identity.account.clone(),
        session: identity.route.clone(),
        generation: identity.generation.clone(),
    };
    let (writer, mut reader) = socket.split();
    let actor = Connection::spawn(Connection {
        session: Session {
            app,
            identity,
            route,
            observer,
            tasks: vec![],
            snapshot: None,
            pending: None,
            idle: false,
            tracker: observation::Tracker::new(),
        },
        writer,
        awaiting: false,
        ping_delivery: None,
        refill: None,
    });
    let period = Duration::from_secs(25);
    let mut timer = time::interval_at(time::Instant::now() + period, period);
    timer.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let end = time::Instant::now() + Duration::from_secs(900);
    let mut refill = None;
    loop {
        let input = tokio::select! {
            _ = time::sleep_until(end) => break,
            _ = time::sleep_until(refill.unwrap_or(end)), if refill.is_some() => Input::Refill,
            changed = released.changed() => {
                if changed.is_err() {break;}
                Input::Released
            }
            changed = seats.changed() => {
                if changed.is_err() {break;}
                Input::Seats
            }
            update = updates.changed() => {
                if update.is_err() {break;}
                let Some(frame) = updates.borrow_and_update().snapshot.clone() else {continue;};
                Input::Snapshot(frame)
            }
            msg = reader.next() => Input::Peer(msg.and_then(Result::ok)),
            _ = timer.tick() => Input::Tick,
        };
        // One outstanding ask bounds backpressure and preserves the wire order.
        let Ok(next) = actor.ask(input).await else {
            break;
        };
        refill = next;
    }
    let _ = actor.stop_gracefully().await;
    actor.wait_for_shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn public_tree_revision_reaches_the_existing_revision_delivery() {
        use crate::auth::tests::{defaults, mongo_fixture};
        let (mut env, db) = mongo_fixture().await;
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let rounds = db.collection::<mongodb::bson::Document>("papers");
        let id = ObjectId::new();
        rounds
            .insert_one(doc! {
                "_id":id, "owner":"private", "submissionChannel":"proxy",
                "status":"changes-requested","sourceSha256":"edition","decisionSlot":"original",
                "contentLicense":"CC-BY-4.0","workSource":{"id":"work","title":"Original"},
                "treeScope":{"node":"root","public":true,"treeId":ObjectId::new().to_hex(),
                    "revision":3_i64,"pinnedRoundIds":[]},
                "findings":[{"status":"confirmed","locator":"private"},{"status":"pending"}]
            })
            .await
            .unwrap();
        let (frame, _) = research_snapshot(&app).await.unwrap();
        assert_eq!(
            frame["revisions"],
            json!([
                {"id":id.to_hex(),"status":"changes-requested","confirmed":1}
            ])
        );
        let (items, _) = choices(&app, "other", &["revision".into()], &frame, true)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(items).unwrap(),
            json!([
                {"id":id.to_hex(),"task":"revision","event_id":format!("revision:{id}")}
            ])
        );
        // MongoDB rejects $filter on a malformed evidence list. This must
        // invalidate the whole snapshot, never silently retire a revision.
        rounds
            .update_one(doc! {"_id":id}, doc! {"$set":{"findings":"invalid"}})
            .await
            .unwrap();
        assert!(research_snapshot(&app).await.is_err());
        rounds
            .update_one(
                doc! {"_id":id},
                doc! {"$set":{"findings":[{"status":"confirmed"}]}},
            )
            .await
            .unwrap();
        assert_eq!(
            research_snapshot(&app).await.unwrap().0["revisions"],
            frame["revisions"]
        );
        env.insert("PAPER_TREES_DISABLED".into(), "1".into());
        let paused = crate::Application::new(defaults(), &env).await.unwrap();
        assert_eq!(
            research_snapshot(&paused).await.unwrap().0["revisions"],
            json!([])
        );
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn mixed_public_revisions_keep_the_exact_current_set_under_concurrent_reads() {
        use crate::auth::tests::{defaults, mongo_fixture};
        let (env, db) = mongo_fixture().await;
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let rounds = crate::papers::collection(&app).await.unwrap();
        app.public_problems
            .evidence_collection(&app.store)
            .await
            .unwrap();
        let mut rows = Vec::new();
        let mut current = Vec::new();
        for group in 0..100 {
            let source = format!("edition-{group}");
            let flat = ObjectId::new();
            let latest = ObjectId::new();
            for id in [flat, latest] {
                rows.push(doc!{"_id":id,"sourceSha256":&source,"decisionSlot":&source,"status":"changes-requested"});
            }
            current.push(latest.to_hex());
            let tree = |id: ObjectId| {
                doc! {
                    "_id":id,"owner":format!("private-{id}"),"status":"changes-requested",
                    "decisionSlot":id.to_hex(),"workSource":{"id":"shared","title":"Same title"},
                    "submissionChannel":"proxy","contentLicense":"CC-BY-4.0",
                    "treeScope":{"treeId":id.to_hex(),"revision":1_i64,"node":"root","public":true,"pinnedRoundIds":[]}
                }
            };
            // Later generation, lower ID. Independent roots of the same
            // work survive, while a newer pending or completed round blocks.
            for blocked in [false, true] {
                let next = ObjectId::new();
                let original = ObjectId::new();
                let mut parent = tree(original);
                parent
                    .get_document_mut("treeScope")
                    .unwrap()
                    .insert("revision", 9_i64);
                rows.push(parent);
                let mut revision = tree(next);
                revision.extend(
                    doc! {"submissionChannel":"browser","revisionTree":original.to_hex(),
                    "revisionDepth":1_i64,"supersedes":original.to_hex()},
                );
                if blocked {
                    revision.insert(
                        "status",
                        if group % 2 == 0 {
                            "pending"
                        } else {
                            "completed"
                        },
                    );
                } else {
                    current.push(next.to_hex());
                }
                rows.push(revision);
            }
            for case in 0..4 {
                let mut excluded = tree(ObjectId::new());
                let scope = excluded.get_document_mut("treeScope").unwrap();
                match case {
                    0 => scope.insert("public", false),
                    1 => scope.insert("pinnedRoundIds", vec![ObjectId::new()]),
                    2 => scope.insert("node", "chapter"),
                    _ => match group % 4 {
                        0 => excluded.insert("submissionChannel", "browser"),
                        1 => excluded.insert("contentLicense", "private"),
                        2 => excluded.insert("status", "withdrawn"),
                        _ => excluded.remove("decisionSlot"),
                    },
                };
                rows.push(excluded);
            }
        }
        assert_eq!(rows.len(), 1000);
        rounds.insert_many(rows).await.unwrap();
        current.sort_unstable_by(|a, b| b.cmp(a));
        let expected = Value::Array(
            current
                .iter()
                .map(|id| json!({"id":id,"status":"changes-requested","confirmed":0}))
                .collect(),
        );
        let read = async || {
            let mut durations = Vec::new();
            for _ in 0..4 {
                let start = std::time::Instant::now();
                let (frame, _) = research_snapshot(&app).await.unwrap();
                durations.push(start.elapsed());
                assert_eq!(frame["revisions"], expected);
            }
            durations
        };
        let mut samples: Vec<_> = futures_util::future::join_all((0..8).map(|_| read()))
            .await
            .into_iter()
            .flatten()
            .collect();
        samples.sort_unstable();
        assert_eq!(samples.len(), 32);
        let p95 = samples[30];
        eprintln!("1000 mixed rounds, 200 revisions, 8 concurrent readers × 4 snapshots: p95={p95:?}, samples={samples:?}");
        assert!(p95 < Duration::from_secs(3));
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn revision_snapshot_reopens_only_for_new_confirmed_evidence_or_a_new_round() {
        use crate::auth::tests::{defaults, mongo_fixture};
        let (env, db) = mongo_fixture().await;
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let rounds = db.collection::<mongodb::bson::Document>("papers");
        let id = ObjectId::new();
        let mut paper = doc! {"_id":id, "status":"changes-requested","sourceSha256":"edition",
        "decisionSlot":"edition","findings":[{"status":"confirmed"}]};
        rounds.insert_one(&paper).await.unwrap();
        let route = ledger::test_route("reader");
        ledger::register(&app, &route, async || Ok(900_000))
            .await
            .unwrap();
        let next = async || {
            let (frame, _) = research_snapshot(&app).await.unwrap();
            let (items, counts) =
                choices(&app, &route.account, &["revision".into()], &frame, false)
                    .await
                    .unwrap();
            coordinator::offer(&app, &route, items, counts)
                .await
                .unwrap()
        };
        let finish = async |delivery: &Delivery| {
            for action in ["received", "accept", "complete"] {
                ledger::apply(
                    &app,
                    &route,
                    &format!("{action}-{}", delivery.delivery_id),
                    &delivery.delivery_id,
                    action,
                )
                .await
                .unwrap()
                .unwrap();
            }
        };
        let first = next().await.unwrap();
        assert_eq!(
            serde_json::to_value(&first.candidate).unwrap(),
            json!({"id":id.to_hex(),"task":"revision","event_id":format!("revision:{id}")})
        );
        finish(&first).await;
        rounds
            .update_one(
                doc! {"_id":id},
                doc! {"$push":{"findings":{"$each":[
                {"status":"dismissed"},{"status":"pending"}]}}},
            )
            .await
            .unwrap();
        assert!(next().await.is_none());
        rounds
            .update_one(
                doc! {"_id":id},
                doc! {"$set":{"findings.2.status":"confirmed"}},
            )
            .await
            .unwrap();
        let changed = next().await.unwrap();
        assert_eq!(changed.candidate, first.candidate);
        assert_ne!(changed.delivery_id, first.delivery_id);
        finish(&changed).await;
        assert!(next().await.is_none());
        let newer = ObjectId::new();
        paper.insert("_id", newer);
        rounds.insert_one(paper).await.unwrap();
        assert_eq!(next().await.unwrap().candidate.id, newer.to_hex());
        app.research_coordinator.shutdown().await.unwrap();
        app.actor_network.shutdown().await;
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn review_offers_reach_old_rounds_when_a_previous_vote_removes_the_cursor() {
        use crate::auth::tests::{defaults, mongo_fixture};
        let (env, db) = mongo_fixture().await;
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let rounds = db.collection::<mongodb::bson::Document>("papers");
        let route = ledger::test_route("reader");
        ledger::register(&app, &route, async || Ok(900_000))
            .await
            .unwrap();
        let paper = |id: ObjectId, status: &str| {
            doc! {"_id":id,"status":status,"owner":id.to_hex(),"slot":0,
            "approvalThreshold":2,"approvals":1,"treeScope":{"node":"root"},
            "votes":[{"account":"first"}],"tickets":[]}
        };
        let next = async || {
            let (frame, _) = research_snapshot(&app).await.unwrap();
            let (items, counts) = choices(&app, &route.account, &["review".into()], &frame, true)
                .await
                .unwrap();
            coordinator::offer(&app, &route, items, counts)
                .await
                .unwrap()
                .unwrap()
        };
        let finish = async |delivery: &Delivery, id: ObjectId| {
            assert_eq!(delivery.candidate.id, id.to_hex());
            for action in ["received", "accept", "complete"] {
                if action == "complete" {
                    // Model the stored report. This account cannot review this round again.
                    rounds
                        .update_one(
                            doc! {"_id":id},
                            doc! {"$push":{"votes":{"account":"reader"}}},
                        )
                        .await
                        .unwrap();
                }
                ledger::apply(
                    &app,
                    &route,
                    &format!("{action}-{}", delivery.delivery_id),
                    &delivery.delivery_id,
                    action,
                )
                .await
                .unwrap()
                .unwrap();
            }
        };
        let [previous, pending, disputed, recent, newest] =
            [1, 2, 3, 4, 5].map(|n| ObjectId::from_bytes([n; 12]));
        rounds.insert_one(paper(previous, "pending")).await.unwrap();
        let first = next().await;
        rounds
            .insert_many([
                paper(recent, "adjudicating"),
                paper(disputed, "adjudicating"),
                paper(pending, "pending"),
            ])
            .await
            .unwrap();
        assert_eq!(next().await.delivery_id, first.delivery_id);
        finish(&first, previous).await;
        let second = next().await;
        finish(&second, pending).await;
        rounds
            .insert_one(paper(newest, "adjudicating"))
            .await
            .unwrap();
        assert_eq!(next().await.candidate.id, disputed.to_hex());
        assert_eq!(
            rounds
                .count_documents(doc! {"tickets.0":{"$exists":true}})
                .await
                .unwrap(),
            0
        );
        app.research_coordinator.shutdown().await.unwrap();
        app.actor_network.shutdown().await;
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn mixed_review_hints_keep_submission_order_for_concurrent_readers() {
        use crate::auth::tests::{defaults, mongo_fixture};
        let (env, db) = mongo_fixture().await;
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let rounds = db.collection::<mongodb::bson::Document>("papers");
        let mut ids: Vec<_> = (0..1000).map(|_| ObjectId::new()).collect();
        ids.sort_unstable();
        let expected: Vec<_> = ids.iter().map(|id| id.to_hex()).collect();
        rounds
            .insert_many(ids.iter().enumerate().rev().map(|(i, id)| {
                let status = if i % 2 == 0 {
                    "pending"
                } else {
                    "adjudicating"
                };
                doc! {"_id":id,"status":status,"owner":format!("author-{}",i/20),"slot":(i%20) as i32,
                "approvalThreshold":2,"approvals":1,"votes":[],"tickets":[]}
            }))
            .await
            .unwrap();
        let (frame, _) = research_snapshot(&app).await.unwrap();
        let read = async |i| {
            let reader = format!("reader-{i}");
            let mut durations = Vec::new();
            for _ in 0..4 {
                let start = std::time::Instant::now();
                let (items, _) = choices(&app, &reader, &["review".into()], &frame, true)
                    .await
                    .unwrap();
                durations.push(start.elapsed());
                assert!(items.iter().map(|item| &item.id).eq(&expected));
            }
            durations
        };
        let mut samples: Vec<_> = futures_util::future::join_all((0..8).map(read))
            .await
            .into_iter()
            .flatten()
            .collect();
        samples.sort_unstable();
        assert_eq!(samples.len(), 32);
        eprintln!(
            "1000 review rounds, 8 readers × 4 queries: p95={:?}",
            samples[30]
        );
        assert!(samples[30] < Duration::from_secs(3));
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn tree_review_candidates_respect_client_scope_and_pause() {
        use crate::auth::tests::{defaults, mongo_fixture};
        use mongodb::bson::doc;
        let (mut env, db) = mongo_fixture().await;
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let rounds = db.collection::<mongodb::bson::Document>("papers");
        let ordinary = doc! {"owner":"author","status":"pending","approvalThreshold":3,
        "votes":[],"tickets":[],"reviewAuthors":["coauthor"]};
        let mut tree = ordinary.clone();
        tree.insert("treeScope", doc! {"node":"root"});
        rounds
            .insert_many((0..12).map(|i| {
                let mut row = tree.clone();
                row.insert("owner", format!("author-{i}"));
                row
            }))
            .await
            .unwrap();
        let tasks = ["review".to_owned()];
        let (frame, _) = research_snapshot(&app).await.unwrap();
        assert_eq!(frame["papers"].as_array().unwrap().len(), 12);
        for (reviewer, trees, expected) in [
            ("author-0", true, 11),
            ("coauthor", true, 0),
            ("old", false, 0),
            ("new", true, 12),
        ] {
            assert_eq!(
                choices(&app, reviewer, &tasks, &frame, trees)
                    .await
                    .unwrap()
                    .0
                    .len(),
                expected
            );
        }
        rounds.insert_one(ordinary).await.unwrap();
        let (frame, _) = research_snapshot(&app).await.unwrap();
        let start = std::time::Instant::now();
        let readers = (0..8).map(|i| format!("reviewer-{i}")).collect::<Vec<_>>();
        let results = futures_util::future::join_all(
            readers
                .iter()
                .enumerate()
                .map(|(i, name)| choices(&app, name, &tasks, &frame, i % 2 == 0)),
        )
        .await;
        let elapsed = start.elapsed();
        eprintln!("13 rounds, 8 concurrent hint readers: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(5));
        for (i, result) in results.into_iter().enumerate() {
            assert_eq!(result.unwrap().0.len(), if i % 2 == 0 { 13 } else { 1 });
        }
        assert_eq!(
            rounds
                .count_documents(doc! {"tickets.0":{"$exists":true}})
                .await
                .unwrap(),
            0
        );
        env.insert("PAPER_TREES_DISABLED".into(), "1".into());
        let paused = crate::Application::new(defaults(), &env).await.unwrap();
        let (frame, _) = research_snapshot(&paused).await.unwrap();
        assert_eq!(frame["papers"].as_array().unwrap().len(), 1);
        assert_eq!(
            choices(&paused, "new", &tasks, &frame, true)
                .await
                .unwrap()
                .0
                .len(),
            1
        );
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn self_directed_research_never_creates_a_new_offer() {
        use crate::auth::tests::{defaults, mongo_fixture};
        use mongodb::bson::doc;

        let (env, db) = mongo_fixture().await;
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let catalog = app
            .public_problems
            .evidence_collection(&app.store)
            .await
            .unwrap();
        let problem = |i: usize| format!("L4H-20261207-120000-{i:04}-Arithmetic");
        let row = |i, stage: &str, status: &str| {
            doc! {
                "problemId":problem(i), "stage":stage, "title":"Test", "tags":[],
                "publicEvidence":{"version":1, "status":status}
            }
        };
        catalog
            .insert_many(
                (1..=129)
                    .map(|i| row(i, "ready", "unproved"))
                    .chain([row(200, "ready", "proved"), row(201, "draft", "unproved")]),
            )
            .await
            .unwrap();
        let route = ledger::test_route("reader");
        let (mut frame, _) = research_snapshot(&app).await.unwrap();
        assert!(
            frame.get("problems").is_none(),
            "snapshot still reads proof candidates"
        );
        assert!(frame.get("discoveryDay").is_none());
        // Even a previously built frame must not create a new delivery.
        frame["problems"] = json!([{"problemId":problem(1)}]);
        frame["discoveryDay"] = json!(20800);
        let tasks = TASKS.map(str::to_owned);
        let (pool, _) = choices(&app, &route.account, &tasks, &frame, false)
            .await
            .unwrap();
        assert!(pool.is_empty());
        assert!(ledger::offer(&app, &route.account, &pool)
            .await
            .unwrap()
            .is_none());
        // A delivery already issued by an older replica must remain recoverable.
        for (task, id) in [("proof", problem(1)), ("discovery", "20800".into())] {
            let legacy = Candidate {
                task: task.into(),
                event_id: format!("{task}:{id}"),
                id,
            };
            let previous = ledger::offer(&app, &route.account, &[legacy])
                .await
                .unwrap()
                .unwrap();
            let resumed = ledger::offer(&app, &route.account, &pool)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(resumed.delivery_id, previous.delivery_id);
            for action in ["received", "skip"] {
                ledger::apply(
                    &app,
                    &route,
                    &format!("{action}-{task}"),
                    &previous.delivery_id,
                    action,
                )
                .await
                .unwrap()
                .unwrap();
            }
            assert!(ledger::offer(&app, &route.account, &pool)
                .await
                .unwrap()
                .is_none());
        }
        db.drop().await.unwrap();
    }

    #[test]
    fn waiting_reason_uses_the_actual_candidate_filter_result() {
        let review = vec!["review".to_owned()];
        let papers = json!({"papers":[],"revisions":[{}]});
        assert_eq!(waiting_reason(&review, &papers, &[]), "not_subscribed");
        assert_eq!(
            waiting_reason(&review, &json!({"papers":[{}]}), &[]),
            "ineligible"
        );
        assert_eq!(
            waiting_reason(&review, &json!({"papers":[]}), &[]),
            "no_candidates"
        );
        for task in ["review", "revision"] {
            let item = Candidate {
                task: task.to_owned(),
                id: "x".to_owned(),
                event_id: format!("{task}:x"),
            };
            assert_eq!(
                waiting_reason(&[task.to_owned()], &papers, &[item]),
                "recent"
            );
        }
    }

    #[test]
    fn subscription_is_scoped_and_unique() {
        for (version, expected) in [
            ("0.10.2", false),
            ("0.9.99", false),
            ("0.10.3", true),
            ("0.11.0", true),
            ("1.0.0", true),
        ] {
            assert_eq!(watcher_trees(version), Some(expected));
        }
        let mut input = json!({"type":"subscribe","version":2,"requestId":"r1","tasks":["proof"],"session":Uuid::new_v4(),"family":"undisclosed"});
        assert!(parse(&input.to_string()).is_ok());
        input["clientVersion"] = json!("0.10.3");
        assert!(parse(&input.to_string()).is_ok());
        assert!(parse(r#"{"type":"next","requestId":"x","clientVersion":"0.10.3"}"#).is_err());
        for (field, value) in [
            ("clientVersion", json!("0.10")),
            ("clientVersion", json!("0.10.3 ")),
            ("clientVersion", json!("0.010.3")),
            ("clientVersion", json!("0.10.3.0")),
            ("requestId", json!("../")),
            ("tasks", json!(["proof", "proof"])),
            ("tasks", json!([])),
            ("tasks", json!(["review", "bogus"])),
            ("subject", json!("other")),
            ("version", json!(1)),
        ] {
            let mut invalid = input.clone();
            invalid[field] = value;
            assert!(parse(&invalid.to_string()).is_err());
        }
        input["type"] = json!("accept");
        assert!(parse(&input.to_string()).is_err());
    }
}
