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
    fn default() -> Self {
        Self(watch::Sender::new(Publication {
            unavailable: true,
            ..Default::default()
        }))
    }
}

impl Feed {
    pub(crate) fn invalidations() -> Self {
        Self(watch::Sender::new(Publication {
            snapshot: Some(INVALIDATE.into()),
            ..Default::default()
        }))
    }

    pub(crate) fn invalidate(&self) {
        self.0.send_modify(|_| {});
    }

    pub(crate) fn publish(&self, window: i64, value: &impl Serialize) {
        self.observe(window, window, value);
    }

    // Confirming the current committed window recovers a transient read failure.
    // An earlier publication returned during lease takeover cannot clear it.
    pub(crate) fn observe(&self, window: i64, expected_window: i64, value: &impl Serialize) {
        self.0.send_if_modified(|state| {
            if !crate::catalog_policy::advances_window(state.window, window) {
                if state.window == Some(window) && window >= expected_window && state.unavailable {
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

    pub(crate) fn failed(&self) {
        self.0.send_if_modified(|state| {
            let changed = !state.unavailable;
            state.unavailable = true;
            changed
        });
    }

    pub(crate) fn upgrade(&self, upgrade: WebSocketUpgrade) -> Response {
        let mut updates = self.0.subscribe();
        updates.mark_changed();
        upgrade
            .max_message_size(1024)
            .max_frame_size(1024)
            .on_upgrade(move |socket| stream(socket, updates))
    }
}

async fn stream(mut socket: WebSocket, mut updates: watch::Receiver<Publication>) {
    let heartbeat = Duration::from_secs(25);
    let mut ticks = time::interval_at(time::Instant::now() + heartbeat, heartbeat);
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut awaiting_pong = false;
    loop {
        let send = tokio::select! {
            result = updates.changed() => {
                if result.is_err() { return; }
                let state = updates.borrow_and_update().clone();
                let frames = state.snapshot.into_iter().chain(state.unavailable.then(|| UNAVAILABLE.into()));
                time::timeout(heartbeat, async {
                    for frame in frames {
                        socket.send(Message::Text(frame)).await?;
                    }
                    Ok(())
                }).await
            }
            frame = socket.recv() => match frame {
                Some(Ok(Message::Pong(_))) => { awaiting_pong = false; continue; }
                Some(Ok(Message::Ping(_))) => continue,
                _ => return,
            },
            _ = ticks.tick() => {
                if awaiting_pong { return; }
                awaiting_pong = true;
                time::timeout(heartbeat, socket.send(Message::Ping(Default::default()))).await
            },
        };
        if !matches!(send, Ok(Ok(()))) {
            return;
        }
    }
}

pub(super) async fn leaderboard(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    app.leaderboard_feed.upgrade(upgrade)
}

pub(super) async fn overview(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    app.catalog_overview.feed.upgrade(upgrade)
}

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

    /// A separately initialized API replica with its production refresh task.
    pub(crate) struct Replica {
        address: std::net::SocketAddr,
        stop: oneshot::Sender<()>,
        server: tokio::task::JoinHandle<()>,
    }

    impl Replica {
        pub(crate) async fn start(app: App) -> Self {
            // Establish the pre-write baseline only once both initial actor loads completed.
            tokio::join!(
                app.leaderboard.wait_for_startup(),
                app.hot_problems.wait_for_startup()
            );
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let routes = crate::router(app.clone()).await.unwrap();
            let (first, warmed) = oneshot::channel();
            let (stop, stopped) = oneshot::channel();
            let server = tokio::spawn(async move {
                let api = axum::serve(listener, routes).with_graceful_shutdown(async {
                    let _ = stopped.await;
                });
                tokio::select! {
                    result = api => result.unwrap(),
                    _ = crate::stats::run(&app, first) => panic!("refresh task stopped"),
                }
            });
            warmed.await.unwrap();
            Self {
                address,
                stop,
                server,
            }
        }

        pub(crate) async fn subscribe(&self, path: &str) -> Client {
            connect_async(format!("ws://{}{path}", self.address))
                .await
                .unwrap()
                .0
        }

        pub(crate) async fn stop(self) {
            self.stop.send(()).unwrap();
            self.server.await.unwrap();
        }
    }

    pub(crate) async fn assert_visible(
        started: time::Instant,
        change: &str,
        observed: impl std::future::Future<Output = ()>,
    ) {
        time::timeout_at(started + Duration::from_secs(10), observed)
            .await
            .unwrap_or_else(|_| panic!("{change}: reader missed 10 s deadline"));
        eprintln!("{change}: {} ms", started.elapsed().as_millis());
    }

    pub(crate) async fn next_value(client: &mut Client) -> Value {
        let frame = client.next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }

    pub(crate) async fn frame(client: &mut Client) -> Value {
        time::timeout(Duration::from_secs(3), next_value(client))
            .await
            .expect("missing pushed snapshot")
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
