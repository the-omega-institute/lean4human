//! Public latest-value streams. A slow reader retains one snapshot per feed.
use super::{App, State};
use crate::stats_redis::{ResearchLease, ResearchOwner, ResearchPresence, SiteRedis};
use axum::{
    extract::ws::{close_code, CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade},
    response::Response,
};
use futures_util::{SinkExt, TryStreamExt};
use mongodb::bson::{doc, oid::ObjectId};
use serde::Serialize;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use tokio::{sync::watch, time};
use uuid::Uuid;

pub(crate) mod binding;
pub(crate) mod coordinator;
mod dispatch;
pub(crate) mod history;
pub(crate) mod ledger;
pub(crate) mod monitor;
pub(crate) mod observation;
pub(crate) mod receipts;

const UNAVAILABLE: &str = r#"{"type":"unavailable"}"#;
pub(super) const MAX_CONNECTIONS: usize = 4096;
const HOT_PUSH_INTERVAL: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(25);
const RESTART_HANDSHAKE: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
struct Publication {
    window: Option<i64>,
    snapshot: Option<Utf8Bytes>,
    unavailable: bool,
}

#[derive(Clone)]
pub(crate) struct Feed(watch::Sender<Publication>);

impl Default for Feed {
    // verus-boundary e3b72e9d10009ab5c505dae4e1e8bdf82e46fdbce8125acf91de0afe1e5aff5b Create the initial unavailable publication in a Tokio watch channel.
    fn default() -> Self {
        Self(watch::Sender::new(Publication {
            unavailable: true,
            ..Default::default()
        }))
    }
}

impl Feed {
    // verus-boundary 1013c0031dce004a92ef22181f41f2baef073367f722eed25fa7f754335042b0 Convert the current watch channel frame to an Axum response body.
    pub(crate) fn snapshot(&self) -> Option<axum::body::Bytes> {
        self.0.borrow().snapshot.clone().map(Into::into)
    }

    // verus-boundary 2af35cc7327be0f54833dd6def289eafe70be3406d26297efcf1579d8df8b3dd Forward a committed window and serializable payload to the watch channel adapter.
    pub(crate) fn publish(&self, window: i64, value: &impl Serialize) {
        self.observe(window, window, value);
    }

    // Confirming the current committed window recovers a transient read failure.
    // An earlier publication returned during lease takeover cannot clear it.
    // verus-boundary e254628dd0b3db9bbee944f66f19ff8d84bdcb414a881d636cf71a691757d2ee Serialize and publish a watch frame after advances_window or recovers_feed accepts the observation.
    pub(crate) fn observe(&self, window: i64, expected_window: i64, value: &impl Serialize) {
        self.0.send_if_modified(|state| {
            if !crate::catalog_policy::advances_window(state.window, window) {
                if crate::catalog_policy::portal::recovers_feed(
                    state.window,
                    window,
                    expected_window,
                    state.unavailable,
                ) {
                    state.unavailable = false;
                    return true;
                }
                return false;
            }
            match serde_json::to_string(value) {
                Ok(json) => {
                    state.window = Some(window);
                    state.snapshot = Some(json.into());
                    state.unavailable = false;
                    true
                }
                Err(_) => {
                    let changed = !state.unavailable;
                    state.unavailable = true;
                    changed
                }
            }
        });
    }

    // verus-boundary bed0a8edc47673c2571cac91f9be3d9a8ee6547e2173794ae7650b61daee99c8 Publish the unavailable frame transition through the watch sender.
    pub(crate) fn failed(&self) {
        self.0.send_if_modified(|state| {
            let changed = !state.unavailable;
            state.unavailable = true;
            changed
        });
    }

    /// The Redis coordinator has already fenced this complete publication by generation.
    /// Its producer can be on another host, with a different wall clock.
    // verus-boundary 9a0a02541551919e75dcb60252cf160790d83e029401b01d4c625cfececd6748 Deliver the JSON representation of an already fenced shared snapshot to the local Tokio watch channel.
    pub(crate) fn replace_shared(&self, snapshot: &impl Serialize) {
        match serde_json::to_string(snapshot) {
            Ok(json) => self.0.send_modify(|state| {
                state.snapshot = Some(json.into());
                state.unavailable = false;
            }),
            Err(_) => self.failed(),
        }
    }

    // verus-boundary 3ebfa95cd1c95c4d09034ee08e0305310a265b616f04748c59ec7bcac2fa204a Encode the public rows once and notify watch receivers only on a changed frame or recovery.
    pub(crate) fn publish_distinct(&self, value: &impl Serialize) {
        let Ok(json) = serde_json::to_string(value) else {
            self.failed();
            return;
        };
        let frame = Utf8Bytes::from(json);
        self.0.send_if_modified(|state| {
            let same = state.snapshot.as_ref() == Some(&frame);
            if !crate::runtime_policy::publish_live_frame(same, state.unavailable) {
                return false;
            }
            state.snapshot = Some(frame);
            state.unavailable = false;
            true
        });
    }

    // verus-boundary e73b6d489a78f0b8f37195f21cd6134cf3e1f3d3912831182b892516b3b2fbac Subscribe to the latest watch frame for immediate delivery on upgrade.
    pub(crate) fn upgrade(
        &self,
        upgrade: WebSocketUpgrade,
        slots: &Arc<Semaphore>,
        shutdown: &watch::Sender<bool>,
        interval: Duration,
    ) -> super::Result<Response> {
        public_stream(
            upgrade,
            slots,
            shutdown,
            interval,
            std::future::ready(Some(self.0.subscribe())),
        )
    }
}

// verus-boundary a77d311714835d39c901417ce6006f83ce4e8432cfc3314322189298a5f1c5a9 Registers a Tokio watch subscriber before Axum upgrade and selects between public snapshot delivery and a bounded restart handshake.
fn public_stream(
    upgrade: WebSocketUpgrade,
    slots: &Arc<Semaphore>,
    shutdown: &watch::Sender<bool>,
    interval: Duration,
    subscribe: impl std::future::Future<Output = Option<watch::Receiver<Publication>>> + Send + 'static,
) -> super::Result<Response> {
    // Register and capture the request ID before Axum detaches the upgrade.
    let request_id = crate::logging::http_request_id().try_get().ok();
    let mut stopping = shutdown.subscribe();
    connect(upgrade, slots, move |mut socket| async move {
        let started = time::Instant::now();
        let reason = tokio::select! {
            biased;
            _ = async { drop(stopping.wait_for(|&stop| stop).await) } => restart(&mut socket).await,
            reason = async {
                let Some(mut updates) = subscribe.await else {
                    return "first_frame_timeout";
                };
                updates.mark_changed();
                stream(&mut socket, updates, interval).await
            } => reason,
        };
        if let Some(request_id) = request_id {
            summer::tracing::info!(
                event = "public_stream_closed",
                %request_id,
                reason,
                duration_ms = started.elapsed().as_millis() as u64,
            );
        }
        drop(stopping);
    })
}

// verus-boundary 3f1233a6392a393143be9ae7b2e131acdc80d5445ec7d856f7623a36cecf7ac7 Hold the shared semaphore permit over the bounded Axum WebSocket upgrade and connection.
fn connect<F, Fut>(
    upgrade: WebSocketUpgrade,
    slots: &Arc<Semaphore>,
    serve: F,
) -> super::Result<Response>
where
    F: FnOnce(WebSocket) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let permit = slots.clone().try_acquire_owned().map_err(|_| {
        super::ApiError(axum::http::StatusCode::SERVICE_UNAVAILABLE, "live_capacity")
    })?;
    Ok(upgrade
        .max_message_size(1024)
        .max_frame_size(1024)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            serve(socket).await;
        }))
}

/// Only connected sockets keep this feed alive. The next reader takes over
/// the producer lock if the current reader leaves.
pub(super) struct Research {
    feed: Feed,
    seats: watch::Sender<Vec<(i64, i32)>>,
    released: watch::Sender<Vec<String>>,
    driver: tokio::sync::Mutex<()>,
}

// verus-boundary f640b7ce5440ea0d1e7b37789534aad1ee251000d1a828cf68c9051ad7b033d5 Reject the retired anonymous endpoint before upgrade or capacity allocation.
pub(super) async fn research() -> impl axum::response::IntoResponse {
    (
        axum::http::StatusCode::UNAUTHORIZED,
        axum::Json(
            json!({"error":"sign_in_required","message":"Run nyxid login and use the authenticated research watcher."}),
        ),
    )
}

// verus-boundary f9be4954f13b382a693303ea692d7902f15e6051b19ec2c37c3291664a361aa7 Attach shared observation and seat watches to authenticated sockets and release the connection leases on shutdown.
fn open_research(
    app: App,
    upgrade: WebSocketUpgrade,
    identity: binding::Binding,
) -> super::Result<Response> {
    let slots = app.live_slots.clone();
    connect(upgrade, &slots, move |socket| async move {
        let session = {
            let mut current = app.research.lock().unwrap();
            current.upgrade().unwrap_or_else(|| {
                let session = Arc::new(Research {
                    feed: Feed(watch::Sender::new(Publication::default())),
                    seats: watch::Sender::new(Vec::new()),
                    released: watch::Sender::new(Vec::new()),
                    driver: Default::default(),
                });
                *current = Arc::downgrade(&session);
                session
            })
        };
        let mut updates = session.feed.0.subscribe();
        updates.mark_changed();
        let observer = Observer {
            redis: Some(identity.redis.clone()),
            owner: ResearchOwner::new(
                &identity.route,
                &identity.generation,
                identity.session,
                &identity.account,
            ),
            current: None,
        };
        tokio::select! {
            _ = dispatch::serve(
                socket, updates, session.seats.subscribe(), session.released.subscribe(),
                observer, app.clone(), identity,
            ) => (),
            _ = session.publish(&app) => (),
        }
    })
}

impl Research {
    // verus-boundary 6cae99f000b9ff4e177a84ea2cbf3b7e73693f7ac8a8a8c18138ff683935e042 Forward timed MongoDB reads and changed Redis inactivity observations over separate Tokio watch channels.
    async fn publish(&self, app: &App) {
        let _driver = self.driver.lock().await;
        let mut ticks = time::interval(Duration::from_secs(5));
        ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            let frame = time::timeout(Duration::from_secs(10), research_snapshot(app)).await;
            match frame {
                Ok(Ok((snapshot, seats))) => {
                    self.feed.publish_distinct(&snapshot);
                    // No ticket data in the public frame. Include invitations so
                    // an expired invitation also wakes its previously busy owner.
                    self.seats.send_if_modified(|old| {
                        if *old == seats {
                            return false;
                        }
                        *old = seats;
                        true
                    });
                    if self.released.receiver_count() > 0 {
                        let ids = observation::inactive_deliveries(app).await;
                        self.released.send_if_modified(|previous| {
                            let wake = ids.iter().any(|id| previous.binary_search(id).is_err());
                            *previous = ids;
                            wake
                        });
                    }
                }
                _ => self.feed.publish_distinct(&json!({"type":"unavailable"})),
            }
        }
    }
}

// verus-boundary fc5017b0f283db4d9ea61cc50456df7981ccbaa16c5a15a0bdbc406bf381b22a Project public rows and private revision and ticket counts from MongoDB and bound result sizes with complete_research_page and ledger::proof_limit.
pub(crate) async fn research_snapshot(
    app: &App,
) -> super::Result<(serde_json::Value, Vec<(i64, i32)>)> {
    #[derive(serde::Deserialize)]
    struct Round {
        _id: ObjectId,
        status: String,
        #[serde(default, rename = "reviewRevision")]
        revision: i64,
        active: i32,
    }
    #[derive(serde::Deserialize)]
    struct Problem {
        #[serde(rename = "problemId")]
        id: String,
    }
    let unavailable = super::ApiError(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "research_unavailable",
    );
    let rounds = crate::papers::collection(app).await?;
    let mut cursor = rounds
        .clone_with_type::<Round>()
        .find(crate::papers::assignment_io::review_pool(app, true))
        .projection(doc! {"_id":1,"status":1,"reviewRevision":1,
        "active":{"$size":{"$filter":{"input":{"$ifNull":["$tickets",[]]},
        "as":"t","cond":{"$gt":["$$t.expiresAt",mongodb::bson::DateTime::now()]}}}}})
        .sort(doc! {"status":1,"_id":-1})
        .limit(4097)
        .max_time(Duration::from_secs(3))
        .await?;
    let mut papers = Vec::new();
    let mut seats = Vec::new();
    while let Some(row) = cursor.try_next().await? {
        if !crate::runtime_policy::complete_research_page(papers.len() + 1) {
            return Err(unavailable);
        }
        papers.push(json!({"id": row._id.to_hex(), "status":row.status}));
        seats.push((row.revision, row.active));
    }
    // A competing public plan or ongoing review blocks the entire edition,
    // even if the most recent submission was returned for changes.
    let mut visible = crate::papers::PUBLIC_STATES.to_vec();
    visible.push("changes-requested");
    let confirmed = doc! {"$size":{"$filter":{"input":{"$ifNull":["$findings",[]]},
    "as":"f","cond":{"$eq":["$$f.status","confirmed"]}}}};
    let mut cursor = rounds
        .aggregate([
            doc! {"$match":{"treeScope":{"$exists":false},"decisionSlot":{"$type":"string"},"sourceSha256":{"$type":"string"},
            "status":{"$in":visible}}},
            doc! {"$group":{"_id":"$sourceSha256",
            "latest":{"$top":{"sortBy":{"_id":-1},"output":{"id":"$_id","confirmed":confirmed}}},
            "busy":{"$max":{"$ne":["$status","changes-requested"]}}}},
            doc! {"$match":{"busy":false}},
            doc! {"$project":{"_id":"$latest.id","confirmed":"$latest.confirmed"}},
            doc! {"$sort":{"_id":-1}},
            doc! {"$limit":4097},
        ])
        .max_time(Duration::from_secs(3))
        .await?;
    let mut revisions = Vec::new();
    while let Some(row) = cursor.try_next().await? {
        if !crate::runtime_policy::complete_research_page(revisions.len() + 1) {
            return Err(unavailable);
        }
        let id = row.get_object_id("_id").map_err(|_| unavailable)?;
        let confirmed = row.get_i32("confirmed").map_err(|_| unavailable)?;
        revisions
            .push(json!({"id":id.to_hex(),"status":"changes-requested","confirmed":confirmed}));
    }
    let mut filter = crate::problems::published_evidence();
    filter.insert("publicEvidence.status", "unproved");
    let problems: Vec<_> = app
        .public_problems
        .evidence_collection(&app.store)
        .await
        .map_err(|_| unavailable)?
        .clone_with_type::<Problem>()
        .find(filter)
        .projection(doc! {"_id":0,"problemId":1})
        .sort(doc! {"problemId":-1})
        .collation(crate::problems::catalog_collation())
        .limit(ledger::proof_limit())
        .max_time(Duration::from_secs(3))
        .await?
        .map_ok(|row| json!({"problemId":row.id,"status":"unproved"}))
        .try_collect()
        .await?;
    Ok((
        json!({"type":"research", "papers":papers,"problems":problems,
        "revisions":revisions,"discoveryDay":crate::identity::now() / 86_400}),
        seats,
    ))
}

#[utoipa::path(get,path="/api/v1/research/presence",operation_id="readResearchPresence",
    responses((status=200,description="Authenticated sessions, the public family list and listed groups of five or more",body=ResearchPresence),
    (status=400,description="No query parameters allowed"),(status=503,description="Session counts unavailable")))]
// verus-boundary bea28c910ff77fac0fdd817a3226c70bf991de81b81a18d6d48483766cb77d43 Reject filters and serialize the fixed public counters from the deployment's Redis clock.
pub(crate) async fn research_presence(
    State(app): State<App>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
) -> super::Result<axum::Json<ResearchPresence>> {
    if query.is_some() {
        return Err(super::ApiError(
            axum::http::StatusCode::BAD_REQUEST,
            "invalid_query",
        ));
    }
    let unavailable = super::ApiError(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "research_presence_unavailable",
    );
    app.public_stats
        .redis()
        .ok_or(unavailable)?
        .research_presence()
        .await
        .map(axum::Json)
        .map_err(|_| unavailable)
}

struct Observer {
    redis: Option<SiteRedis>,
    owner: ResearchOwner,
    current: Option<(Uuid, bool, String)>,
}

impl Observer {
    // verus-boundary 3524a5041b016bfda9b330d0bd3b791070e8264d9d130294b471cf979d8a4092 Apply valid_research_update to the authenticated route, then update its Redis presence.
    async fn declare(&mut self, id: Uuid, family: &str, working: bool) -> bool {
        let family = family.trim();
        let current = self.current.as_ref();
        if !crate::runtime_policy::valid_research_update(
            !family.is_empty(),
            current.is_some(),
            current.is_some_and(|(session, _, _)| *session == id),
            current.is_some_and(|(_, _, previous)| previous.eq_ignore_ascii_case(family)),
        ) {
            return false;
        }
        if current.is_some_and(|(_, state, _)| *state == working) {
            return true;
        }
        let action = if current.is_some() {
            ResearchLease::Renew
        } else {
            ResearchLease::Register
        };
        self.current = Some((id, working, family.to_owned()));
        self.write(action).await;
        true
    }

    // verus-boundary ea1d59eb6b9da89a8285cadd6ffe8c293573758a1959b2a613e9f24c6de1d445 Bound the optional Redis operation and stop writing for a superseded socket without affecting its candidate feed.
    async fn write(&mut self, action: ResearchLease) {
        let (Some(redis), Some((session, state, family))) = (&self.redis, &self.current) else {
            return;
        };
        let request = redis.research_lease(*session, &self.owner, action, *state, family);
        if let Ok(Ok(false)) = time::timeout(Duration::from_millis(250), request).await {
            self.redis = None;
        }
    }
}

/// Keep the restart signal visible to upgrades racing HTTP shutdown.
// verus-boundary fe11ef4a411e4d2e1f91eec48f677a4cc5d29705c838232edb898b1f26001ca6 Notify upgraded Axum handlers and bound the wait for their Tokio watch receivers to drop.
pub(super) async fn drain_public_streams(shutdown: &watch::Sender<bool>, started: time::Instant) {
    if time::timeout_at(
        started + RESTART_HANDSHAKE + Duration::from_secs(1),
        shutdown.closed(),
    )
    .await
    .is_err()
    {
        summer::tracing::warn!(
            event = "public_stream_drain_timeout",
            remaining = shutdown.receiver_count(),
        );
    }
}

// verus-boundary 669d797bd32ea9cb8c115eabc844f5402b4387d423fa718e38631df4de2fdde4 Send a WebSocket restart close frame and report the bounded transport handshake outcome.
async fn restart(socket: &mut WebSocket) -> &'static str {
    let handshake = async {
        let close = CloseFrame {
            code: close_code::RESTART,
            reason: "service restart".into(),
        };
        socket.send(Message::Close(Some(close))).await?;
        while let Some(frame) = socket.recv().await {
            if matches!(frame?, Message::Close(_)) {
                return Ok::<_, axum::Error>("restart_ack");
            }
        }
        Ok("restart_eof")
    };
    match time::timeout(RESTART_HANDSHAKE, handshake).await {
        Ok(Ok(reason)) => reason,
        Ok(Err(_)) => "restart_error",
        Err(_) => "restart_timeout",
    }
}

// verus-boundary 4e76d160ab8e77dec1d25e1099ed9765a713722926c0f257bd51e280ba806122 Exchange bounded WebSocket frames, drive verified socket_step heartbeats and report the terminating I/O outcome.
async fn stream(
    socket: &mut WebSocket,
    mut updates: watch::Receiver<Publication>,
    interval: Duration,
) -> &'static str {
    use crate::runtime_policy::{socket_step, SocketEvent, SocketStep};
    let heartbeat = HEARTBEAT;
    let mut ticks = time::interval_at(time::Instant::now() + heartbeat, heartbeat);
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut awaiting_pong = false;
    let mut next_frame = time::Instant::now();
    loop {
        let event = tokio::select! {
            result = async {
                if !interval.is_zero() && next_frame > time::Instant::now() {
                    time::sleep_until(next_frame).await;
                }
                updates.changed().await
            } => {
                if result.is_err() { return "feed_closed"; }
                let state = updates.borrow_and_update().clone();
                let frames = state.snapshot.into_iter().chain(state.unavailable.then(|| UNAVAILABLE.into()));
                let sent = time::timeout(heartbeat, async {
                    for frame in frames {
                        socket.send(Message::Text(frame)).await?;
                    }
                    Ok::<_, axum::Error>(())
                }).await;
                match sent {
                    Ok(Ok(())) => (),
                    Ok(Err(_)) => return "send_error",
                    Err(_) => return "send_timeout",
                }
                next_frame = time::Instant::now() + interval;
                continue;
            }
            frame = socket.recv() => match frame {
                Some(Ok(Message::Close(_))) => {
                    // Tungstenite queued the reply on read. Flush it before dropping the socket.
                    match time::timeout(heartbeat, socket.flush()).await {
                        Ok(Ok(())) => {
                            // An immediate upstream EOF can overtake the reply at the public relay.
                            time::sleep(Duration::from_millis(250)).await;
                            return "peer_close";
                        }
                        Ok(Err(_)) => return "close_error",
                        Err(_) => return "close_timeout",
                    }
                }
                Some(Ok(Message::Pong(_))) => SocketEvent::Pong,
                Some(Ok(Message::Ping(_))) => SocketEvent::Ping,
                Some(Err(_)) => return "read_error",
                None => return "eof",
                _ => SocketEvent::Other,
            },
            _ = ticks.tick() => SocketEvent::Tick,
        };
        let heartbeat_tick = matches!(event, SocketEvent::Tick);
        match socket_step(awaiting_pong, event) {
            SocketStep::Wait(pending) => awaiting_pong = pending,
            SocketStep::Close => {
                return if heartbeat_tick {
                    "pong_timeout"
                } else {
                    "unexpected_frame"
                }
            }
            SocketStep::SendPing => {
                awaiting_pong = true;
                match time::timeout(heartbeat, socket.send(Message::Ping(Default::default()))).await
                {
                    Ok(Ok(())) => (),
                    Ok(Err(_)) => return "ping_error",
                    Err(_) => return "ping_timeout",
                }
            }
        }
    }
}

// verus-boundary 375e076f3ebbe8e33a47d893c5c2131c1bf04c1eac2a6c004e266b9c6552fb9b Upgrade the HTTP connection for leaderboard publications.
pub(super) async fn leaderboard(
    State(app): State<App>,
    upgrade: WebSocketUpgrade,
) -> super::Result<Response> {
    app.leaderboard_feed.upgrade(
        upgrade,
        &app.live_slots,
        &app.public_stream_shutdown,
        Duration::ZERO,
    )
}

// verus-boundary 8bab3110ca8f1ce7fe9308a9d812f750a3b3cd0a07ead2479b9720c1257a4aa2 Upgrade the HTTP connection for catalog overview publications.
pub(super) async fn overview(
    State(app): State<App>,
    upgrade: WebSocketUpgrade,
) -> super::Result<Response> {
    app.catalog_overview.feed.upgrade(
        upgrade,
        &app.live_slots,
        &app.public_stream_shutdown,
        Duration::ZERO,
    )
}

// verus-boundary 569d7ebdf2131c4d90455951233b3d0d5d15bfdd608f73e25732e1629fa8c466 Upgrade the HTTP connection for the requested locale and hold its semaphore slot through disconnect.
pub(super) async fn hot(
    State(app): State<App>,
    axum::extract::Query(query): axum::extract::Query<super::LocaleQuery>,
    upgrade: WebSocketUpgrade,
) -> super::Result<Response> {
    app.hot_feed.locale(query.resolve()?)?.upgrade(
        upgrade,
        &app.live_slots,
        &app.public_stream_shutdown,
        HOT_PUSH_INTERVAL,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::{routing::get, Router};
    use futures_util::StreamExt;
    use serde_json::{json, Value};
    use tokio::{net::TcpListener, sync::oneshot};
    use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

    pub(crate) type Client = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

    #[tokio::test]
    async fn authenticated_presence_binds_one_route_and_one_custom_family() {
        let mut observer = Observer {
            redis: None,
            owner: ResearchOwner::new("route", "generation", Uuid::new_v4(), "alice"),
            current: None,
        };
        let id = Uuid::new_v4();
        assert!(!observer.declare(id, "  ", false).await);
        assert!(observer.current.is_none());
        assert!(observer.declare(id, "  Custom Model  ", false).await);
        assert!(observer.declare(id, "custom model", true).await);
        assert!(matches!(observer.current, Some((_, true, _))));
        assert!(!observer.declare(id, "claude", true).await);
        assert!(!observer.declare(id, "different custom model", true).await);
        assert!(!observer.declare(Uuid::new_v4(), "custom model", true).await);
    }

    pub(crate) async fn frame(client: &mut Client) -> Value {
        let frame = time::timeout(Duration::from_secs(7), client.next())
            .await
            .expect("missing pushed snapshot")
            .unwrap()
            .unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }

    async fn expect_restart(client: &mut Client) {
        use tokio_tungstenite::tungstenite::{protocol::frame::coding::CloseCode, Message};
        assert!(matches!(
            client.next().await,
            Some(Ok(Message::Close(Some(close)))) if close.code == CloseCode::Restart
        ));
    }

    #[tokio::test]
    async fn pending_and_late_upgrades_get_restart_before_the_cached_snapshot() {
        let feed = Feed::default();
        feed.publish_distinct(&json!({"total": 7}));
        let slots = Arc::new(Semaphore::new(1));
        let permits = slots.clone();
        let shutdown = watch::Sender::new(false);
        let signal = shutdown.clone();
        let api = Router::new().route(
            "/live",
            get(move |ws: WebSocketUpgrade| async move {
                let response = feed.upgrade(ws, &permits, &signal, Duration::ZERO);
                // Hold the first HTTP response so on_upgrade cannot run during drain.
                if !*signal.borrow() {
                    signal.send_replace(true);
                    drain_public_streams(&signal, time::Instant::now()).await;
                }
                response
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/live", listener.local_addr().unwrap());
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, api)
                .with_graceful_shutdown(async { stopped.await.unwrap() })
                .await
                .unwrap();
        });
        let started = time::Instant::now();
        time::timeout(Duration::from_secs(4), async {
            let (mut client, _) = connect_async(&url).await.unwrap();
            assert!(started.elapsed() >= Duration::from_secs(3));
            expect_restart(&mut client).await;
            client.flush().await.unwrap();
            shutdown.closed().await;
        })
        .await
        .expect("pending upgrade blocked drain");
        time::timeout(Duration::from_secs(1), async {
            let (mut client, _) = connect_async(&url).await.unwrap();
            expect_restart(&mut client).await;
            client.flush().await.unwrap();
            shutdown.closed().await;
            assert_eq!(slots.available_permits(), 1);
        })
        .await
        .expect("late upgrade missed shutdown");
        stop.send(()).unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn public_streams_share_capacity_and_send_only_the_latest_changed_rows() {
        let feed = Feed::default();
        let slots = Arc::new(Semaphore::new(1));
        let router_feed = feed.clone();
        let router_slots = slots.clone();
        let shutdown = watch::Sender::new(false);
        let endpoint = get(move |ws: WebSocketUpgrade| async move {
            router_feed.upgrade(ws, &router_slots, &shutdown, Duration::from_millis(200))
        });
        let api = Router::new()
            .route("/hot", endpoint.clone())
            .route("/ledger", endpoint);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("ws://{}", listener.local_addr().unwrap());
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, api)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
        });
        let rows = |total| json!({"problems":[{"voteCount":total, "voted":false}]});
        feed.publish_distinct(&rows(1));
        let (mut client, _) = connect_async(format!("{base}/hot")).await.unwrap();
        assert_eq!(frame(&mut client).await, rows(1));
        let error = connect_async(format!("{base}/ledger")).await.unwrap_err();
        assert!(
            matches!(error, tokio_tungstenite::tungstenite::Error::Http(r) if r.status() == 503)
        );

        let mut observer = feed.0.subscribe();
        feed.publish_distinct(&rows(1));
        assert!(!observer.has_changed().unwrap());
        feed.publish_distinct(&rows(2));
        feed.publish_distinct(&rows(3));
        assert!(observer.changed().await.is_ok());
        assert_eq!(frame(&mut client).await, rows(3));
        client.close(None).await.unwrap();
        drop(
            time::timeout(Duration::from_secs(3), slots.acquire())
                .await
                .unwrap()
                .unwrap(),
        );
        let (mut next, _) = connect_async(format!("{base}/ledger")).await.unwrap();
        assert_eq!(frame(&mut next).await, rows(3));
        next.close(None).await.unwrap();
        stop.send(()).unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn public_streams_acknowledge_peer_close_and_drain_on_restart() {
        let logs = crate::logging::tests::Buffer::default();
        let writer = logs.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_writer(move || writer.clone())
            .finish();
        let _guard = summer::tracing::subscriber::set_default(subscriber);
        use tokio_tungstenite::tungstenite::{
            error::ProtocolError,
            protocol::{frame::coding::CloseCode, CloseFrame},
            Error, Message,
        };

        let feed = Feed::default();
        let snapshot = json!({"type":"research", "papers":[], "problems":[]});
        feed.publish_distinct(&snapshot);
        let mut app =
            crate::Application::new(crate::auth::tests::defaults(), &crate::Settings::new())
                .await
                .unwrap();
        let slots = Arc::new(Semaphore::new(4));
        Arc::get_mut(&mut app).unwrap().live_slots = slots.clone();
        let permits = slots.clone();
        let shutdown = app.public_stream_shutdown.clone();
        let signal = shutdown.clone();
        let api = Router::new()
            .route("/receipts", get(receipts::subscribe))
            .with_state(app.clone())
            .route(
                "/live",
                get(move |ws: WebSocketUpgrade| async move {
                    feed.upgrade(ws, &permits, &signal, Duration::ZERO)
                }),
            )
            .layer(axum::middleware::from_fn(crate::logging::request));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("ws://{addr}/live");
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, api)
                .with_graceful_shutdown(async { stopped.await.unwrap() })
                .await
                .unwrap();
            shutdown.send_replace(true);
            drain_public_streams(&shutdown, time::Instant::now()).await;
        });
        let subscribe = || async {
            let (mut client, response) = connect_async(&url).await.unwrap();
            assert_eq!(frame(&mut client).await, snapshot);
            (
                client,
                response.headers()["x-request-id"]
                    .to_str()
                    .unwrap()
                    .to_owned(),
            )
        };
        let ((mut coded, a), (mut empty, b), (lost, c), (mut invalid, d)) =
            tokio::join!(subscribe(), subscribe(), subscribe(), subscribe());
        let done = CloseFrame {
            code: CloseCode::Normal,
            reason: "private close reason".into(),
        };
        time::timeout(Duration::from_secs(3), async {
            drop(lost);
            invalid.send(Message::Binary(vec![1].into())).await.unwrap();
            let closing = time::Instant::now();
            coded.close(Some(done.clone())).await.unwrap();
            empty.close(None).await.unwrap();
            assert_eq!(
                coded.next().await.unwrap().unwrap(),
                Message::Close(Some(done))
            );
            assert_eq!(empty.next().await.unwrap().unwrap(), Message::Close(None));
            assert!(matches!(
                invalid.next().await,
                Some(Err(Error::Protocol(
                    ProtocolError::ResetWithoutClosingHandshake
                )))
            ));
            drop(slots.acquire_many(4).await.unwrap());
            assert!(closing.elapsed() >= Duration::from_millis(250));
        })
        .await
        .expect("close handshake or slot release timed out");
        let ((mut ack, e), (mut silent, f), (mut broken, g)) =
            tokio::join!(subscribe(), subscribe(), subscribe());
        // No publisher is running. Shutdown must interrupt the first receipt read.
        let (mut pending, response) = connect_async(format!("ws://{addr}/receipts"))
            .await
            .unwrap();
        let receipt_id = response.headers()["x-request-id"]
            .to_str()
            .unwrap()
            .to_owned();
        time::timeout(
            Duration::from_secs(1),
            app.public_problems.receipts.wake.notified(),
        )
        .await
        .expect("receipt socket did not request a fresh window");
        assert_eq!(slots.available_permits(), 0);
        let started = time::Instant::now();
        stop.send(()).unwrap();
        time::timeout(Duration::from_secs(4), async {
            time::timeout(Duration::from_secs(1), expect_restart(&mut pending))
                .await
                .expect("shutdown waited for the first receipt frame");
            pending.flush().await.unwrap();
            for client in [&mut ack, &mut silent, &mut broken] {
                expect_restart(client).await;
            }
            ack.flush().await.unwrap();
            drop(broken);
            // Do not flush the queued response on the silent socket.
            server.await.unwrap();
            assert!(started.elapsed() >= RESTART_HANDSHAKE);
            assert_eq!(slots.available_permits(), 4);
        })
        .await
        .expect("silent reader blocked shutdown");
        {
            let bytes = logs.0.lock().unwrap();
            let raw = std::str::from_utf8(&bytes).unwrap();
            assert!(!raw.contains("private close reason"));
            let events: Vec<Value> = raw
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            for (id, expected) in [
                (a, "peer_close"),
                (b, "peer_close"),
                (c, "read_error"),
                (d, "unexpected_frame"),
                (e, "restart_ack"),
                (f, "restart_timeout"),
                (g, "restart_error"),
                (receipt_id, "restart_ack"),
            ] {
                let mut records = events
                    .iter()
                    .map(|e| &e["fields"])
                    .filter(|f| f["event"] == "public_stream_closed" && f["request_id"] == id);
                let record = records.next().expect("missing public stream termination");
                assert_eq!(record["reason"], expected);
                assert!(record["duration_ms"].is_number());
                assert!(records.next().is_none());
            }
        }
    }

    #[tokio::test]
    async fn websockets_start_at_the_latest_committed_window_and_recover_after_failure() {
        let feed = Feed::default();
        let endpoint = feed.clone();
        let slots = Arc::new(Semaphore::new(2));
        let shutdown = watch::Sender::new(false);
        let api = Router::new().route(
            "/live",
            get(move |ws: WebSocketUpgrade| async move {
                endpoint.upgrade(ws, &slots, &shutdown, Duration::ZERO)
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/live", listener.local_addr().unwrap());
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, api)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .unwrap()
        });
        let (mut first, _) = connect_async(&url).await.unwrap();
        assert_eq!(frame(&mut first).await, json!({"type":"unavailable"}));
        feed.publish(2, &json!({"total":7}));
        assert_eq!(frame(&mut first).await, json!({"total":7}));
        feed.failed();
        assert_eq!(frame(&mut first).await, json!({"total":7}));
        assert_eq!(frame(&mut first).await, json!({"type":"unavailable"}));
        first.close(None).await.unwrap();
        feed.publish(1, &json!({"total":0}));
        let (mut reconnect, _) = connect_async(&url).await.unwrap();
        assert_eq!(frame(&mut reconnect).await, json!({"total":7}));
        assert_eq!(frame(&mut reconnect).await, json!({"type":"unavailable"}));
        feed.observe(2, 3, &json!({"total":7}));
        feed.observe(2, 2, &json!({"total":7}));
        assert_eq!(frame(&mut reconnect).await, json!({"total":7}));
        feed.publish(3, &json!({"total":8}));
        assert_eq!(frame(&mut reconnect).await, json!({"total":8}));
        reconnect.close(None).await.unwrap();
        stop.send(()).unwrap();
        server.await.unwrap();
    }
}
