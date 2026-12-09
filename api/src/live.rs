//! Public latest-value streams. A slow reader retains one snapshot per feed.
use super::{App, State};
use axum::{
    extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade},
    response::Response,
};
use serde::Serialize;
use std::time::Duration;
use tokio::{sync::watch, time};

const UNAVAILABLE: &str = r#"{"type":"unavailable"}"#;
const INVALIDATE: &str = r#"{"type":"invalidate"}"#;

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

    // verus-boundary ce90fc07fcf23c43a9071e1f32e205eddfbdcaa6ae1809e47568e6027f62795e Initialize a watch channel with the invalidation protocol frame.
    pub(crate) fn invalidations() -> Self {
        Self(watch::Sender::new(Publication {
            snapshot: Some(INVALIDATE.into()),
            ..Default::default()
        }))
    }

    // verus-boundary 17d42eea103d3f8201c8792cb76fea45cf75098a6af5639aabf31fff9c694ef6 Notify the Tokio watch receivers to reread the current publication.
    pub(crate) fn invalidate(&self) {
        self.0.send_modify(|_| {});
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

    // verus-boundary 853cbb7d2180d087cca64ae3f329276968efc5df36bd4ffd9936ec94513f4fa1 Register the Axum WebSocket upgrade with bounded frames and a watch receiver.
    pub(crate) fn upgrade(&self, upgrade: WebSocketUpgrade) -> Response {
        let mut updates = self.0.subscribe();
        updates.mark_changed();
        upgrade
            .max_message_size(1024)
            .max_frame_size(1024)
            .on_upgrade(move |socket| stream(socket, updates))
    }
}

// verus-boundary 48e04d1b519deadadd163a4ac7a298308242a62b4485a862fc576c32b2471c23 Exchange bounded WebSocket frames and drive the verified socket_step heartbeat transitions.
async fn stream(mut socket: WebSocket, mut updates: watch::Receiver<Publication>) {
    use crate::runtime_policy::{socket_step, SocketEvent, SocketStep};
    let heartbeat = Duration::from_secs(25);
    let mut ticks = time::interval_at(time::Instant::now() + heartbeat, heartbeat);
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut awaiting_pong = false;
    loop {
        let event = tokio::select! {
            result = updates.changed() => {
                if result.is_err() { return; }
                let state = updates.borrow_and_update().clone();
                let frames = state.snapshot.into_iter().chain(state.unavailable.then(|| UNAVAILABLE.into()));
                let sent = time::timeout(heartbeat, async {
                    for frame in frames {
                        socket.send(Message::Text(frame)).await?;
                    }
                    Ok::<_, axum::Error>(())
                }).await;
                if !matches!(sent, Ok(Ok(()))) { return; }
                continue;
            }
            frame = socket.recv() => match frame {
                Some(Ok(Message::Pong(_))) => SocketEvent::Pong,
                Some(Ok(Message::Ping(_))) => SocketEvent::Ping,
                _ => SocketEvent::Other,
            },
            _ = ticks.tick() => SocketEvent::Tick,
        };
        match socket_step(awaiting_pong, event) {
            SocketStep::Wait(pending) => awaiting_pong = pending,
            SocketStep::Close => return,
            SocketStep::SendPing => {
                awaiting_pong = true;
                if !matches!(
                    time::timeout(heartbeat, socket.send(Message::Ping(Default::default()))).await,
                    Ok(Ok(()))
                ) {
                    return;
                }
            }
        }
    }
}

// verus-boundary 5e0e4116d5bbcfa3880d7328cb513a87500db277928888d7d73d6a4213e39d4a Upgrade the HTTP connection for leaderboard publications.
pub(super) async fn leaderboard(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    app.leaderboard_feed.upgrade(upgrade)
}

// verus-boundary a7310adf6318a0b43b7e026740d68c0d4db81216b3fd977e21f35901df644aeb Upgrade the HTTP connection for catalog overview publications.
pub(super) async fn overview(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    app.catalog_overview.feed.upgrade(upgrade)
}

// verus-boundary 0cb152457c19e1f60a3a75f739125b49154a4fd4f67ddf5bcde759aa7a0742a5 Upgrade the HTTP connection for hot-problem invalidations.
pub(super) async fn hot(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    app.hot_feed.upgrade(upgrade)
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

    pub(crate) async fn frame(client: &mut Client) -> Value {
        let frame = time::timeout(Duration::from_secs(3), client.next())
            .await
            .expect("missing pushed snapshot")
            .unwrap()
            .unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn websockets_start_at_the_latest_committed_window_and_recover_after_failure() {
        let feed = Feed::default();
        let endpoint = feed.clone();
        let api = Router::new().route(
            "/live",
            get(move |ws: WebSocketUpgrade| async move { endpoint.upgrade(ws) }),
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
