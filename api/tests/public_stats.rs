//! Independent HTTP/WS replicas sharing only MongoDB and Redis.
use crate::{live::tests::Client, App, Settings};
use axum::http::{HeaderMap, Method};
use futures_util::StreamExt;
use serde_json::Value;
use std::time::Duration;
use std::{future::Future, net::SocketAddr};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle, time::Instant};
use tokio_tungstenite::connect_async;

pub(crate) fn enable_redis(settings: &mut Settings) {
    settings.insert(
        "REDIS_URL".into(),
        std::env::var("TEST_REDIS_URL").expect("isolated Redis"),
    );
}

pub(crate) struct Replica {
    address: SocketAddr,
    http: reqwest::Client,
    stop: oneshot::Sender<()>,
    server: JoinHandle<()>,
}

impl Replica {
    pub(crate) async fn start(app: App) -> Self {
        Self::serve(app, true).await
    }

    pub(crate) async fn without_subscriber(app: App) -> Self {
        Self::serve(app, false).await
    }

    async fn serve(app: App, subscribe: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let http = app.http.clone();
        let router = crate::router(app.clone()).await.unwrap();
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            let api = axum::serve(listener, router).with_graceful_shutdown(async {
                let _ = stopped.await;
            });
            tokio::select! {
                result = api => result.unwrap(),
                _ = crate::stats::run(&app), if subscribe => panic!("public stats service exited"),
            }
        });
        Self {
            address,
            http,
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

    pub(crate) async fn request(
        &self,
        method: Method,
        path: &str,
        headers: &HeaderMap,
        body: Value,
        status: u16,
    ) -> Value {
        let response = self
            .http
            .request(method, format!("http://{}{path}", self.address))
            .headers(headers.clone())
            .json(&body)
            .send()
            .await
            .unwrap();
        let actual = response.status();
        let bytes = response.bytes().await.unwrap();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        assert_eq!(actual.as_u16(), status, "{path} {value}");
        value
    }

    pub(crate) async fn stop(self) {
        self.stop.send(()).unwrap();
        self.server.await.unwrap();
    }
}

pub(crate) async fn visible<F: Future>(start: Instant, operation: &str, read: F) -> F::Output {
    let result = tokio::time::timeout_at(start + Duration::from_secs(10), read)
        .await
        .unwrap_or_else(|_| panic!("{operation}: exceeded write-to-read limit of 10s"));
    eprintln!(
        "public_stats_latency operation={operation:?} elapsed_ms={:.3}",
        start.elapsed().as_secs_f64() * 1e3
    );
    result
}

pub(crate) async fn snapshot(socket: &mut Client, matches: impl Fn(&Value) -> bool) -> Value {
    loop {
        let packet = socket
            .next()
            .await
            .expect("WS closed before expected snapshot")
            .unwrap();
        if !packet.is_text() {
            continue;
        }
        let data: Value = serde_json::from_str(packet.to_text().unwrap()).unwrap();
        if matches(&data) {
            return data;
        }
    }
}

pub(crate) async fn hot_read(
    socket: &mut Client,
    matches: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let reply = snapshot(socket, |v| {
        v["problems"].as_array().is_some_and(|rows| matches(rows))
    })
    .await;
    reply["problems"].as_array().unwrap().clone()
}
