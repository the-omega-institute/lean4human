use crate::{router, App};
use axum::{
    body::{to_bytes, Body},
    http::{HeaderMap, Method, Request, StatusCode},
};
use serde_json::{json, Value};
use tower::ServiceExt;

#[tokio::test]
async fn restart_waits_for_an_upgrade_registered_during_http_shutdown() {
    use axum::{extract::ws::WebSocketUpgrade, routing::get, Router};
    use futures_util::{SinkExt, StreamExt};
    use std::{sync::Arc, time::Duration};
    use tokio::sync::{watch, Notify, Semaphore};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{protocol::frame::coding::CloseCode, Message},
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let stop = Arc::new(Notify::new());
    let stopping = stop.clone();
    let resume = Arc::new(Notify::new());
    let ready = resume.clone();
    let streams = watch::Sender::new(false);
    let signal = streams.clone();
    let routes = Router::new().route(
        "/live",
        get(move |ws: WebSocketUpgrade| async move {
            stop.notify_one();
            // Hold the HTTP upgrade until shutdown has started, without registering a receiver.
            resume.notified().await;
            assert!(*signal.borrow());
            crate::live::Feed::default().upgrade(
                ws,
                &Arc::new(Semaphore::new(1)),
                &signal,
                Duration::ZERO,
            )
        }),
    );
    let mut server = tokio::spawn(async move {
        crate::serve_http(listener, routes, &streams, async move {
            stopping.notified().await;
            ready.notify_one();
        })
        .await
        .unwrap();
    });
    let (mut socket, _) = connect_async(format!("ws://{address}/live")).await.unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(1), socket.next())
        .await
        .unwrap();
    assert!(
        matches!(frame, Some(Ok(Message::Close(Some(close)))) if close.code == CloseCode::Restart)
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut server)
            .await
            .is_err()
    );
    socket.flush().await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn restart_reaches_subscribers_before_pending_http_completes() {
    use axum::{extract::ws::WebSocketUpgrade, routing::get, Router};
    use futures_util::{SinkExt, StreamExt};
    use std::{sync::Arc, time::Duration};
    use tokio::sync::{oneshot, watch, Semaphore};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{protocol::frame::coding::CloseCode, Message},
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let (release, pending) = watch::channel(());
    let entered = Arc::new(tokio::sync::Notify::new());
    let waiting = entered.clone();
    let streams = watch::Sender::new(false);
    let signal = streams.clone();
    let feed = crate::live::Feed::default();
    feed.publish_distinct(&json!({"ready":true}));
    let routes = Router::new()
        .route(
            "/live",
            get(move |ws: WebSocketUpgrade| async move {
                feed.upgrade(ws, &Arc::new(Semaphore::new(1)), &signal, Duration::ZERO)
            }),
        )
        .route(
            "/slow",
            get(move || {
                let mut pending = pending.clone();
                let entered = entered.clone();
                async move {
                    entered.notify_one();
                    pending.changed().await.unwrap();
                    "done"
                }
            }),
        );
    let server = tokio::spawn(async move {
        crate::serve_http(listener, routes, &streams, async { stopped.await.unwrap() })
            .await
            .unwrap();
    });
    let (mut socket, _) = connect_async(format!("ws://{address}/live")).await.unwrap();
    assert!(matches!(socket.next().await, Some(Ok(Message::Text(_)))));
    let request = tokio::spawn(reqwest::get(format!("http://{address}/slow")));
    tokio::time::timeout(Duration::from_secs(3), waiting.notified())
        .await
        .unwrap();
    stop.send(()).unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(2), socket.next()).await;
    release.send(()).unwrap();
    assert_eq!(
        request.await.unwrap().unwrap().text().await.unwrap(),
        "done"
    );
    if frame.is_ok() {
        socket.flush().await.unwrap();
    }
    server.await.unwrap();
    assert!(
        matches!(frame, Ok(Some(Ok(Message::Close(Some(close))))) if close.code == CloseCode::Restart)
    );
}

pub(crate) async fn call(
    app: &App,
    method: Method,
    path: &str,
    headers: HeaderMap,
    body: Value,
) -> (StatusCode, HeaderMap, Value) {
    // Simulate current agent clients when a test exercises an existing domain operation.
    // Tests that check missing or malformed declarations call raw_call directly.
    let mut body = body;
    if path.starts_with("/api/v1/")
        && !path.starts_with("/api/v1/account/agent-disclosures/")
        && matches!(
            method,
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        )
        && crate::auth::proxy_request(&headers)
        && body.get("agentDisclosure").is_none()
    {
        if body.is_null() {
            body = json!({});
        }
        if let Some(object) = body.as_object_mut() {
            object.insert("agentDisclosure".into(), json!({"agents":[{"tool":"test-client","model":"fixture-v1","role":"exercise the original route"}]}));
        }
    }
    raw_call(app, method, path, headers, body).await
}

pub(crate) async fn raw_call(
    app: &App,
    method: Method,
    path: &str,
    headers: HeaderMap,
    body: Value,
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    req.headers_mut().extend(headers);
    let (parts, body) = router(app.clone())
        .await
        .unwrap()
        .oneshot(req)
        .await
        .unwrap()
        .into_parts();
    let bytes = to_bytes(body, 8 << 20).await.unwrap();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
pub(crate) async fn expect(
    app: &App,
    m: Method,
    path: &str,
    h: &HeaderMap,
    body: Value,
    status: u16,
) -> Value {
    let (s, _, value) = call(app, m, path, h.clone(), body).await;
    assert_eq!(s.as_u16(), status);
    value
}

#[path = "public_stats.rs"]
pub(crate) mod public_stats;

#[test]
fn startup_selects_tls_provider_before_dispatch() {
    // The provider is process-wide. Isolate this check from other client tests.
    const CHILD: &str = "L4H_TEST_TLS_STARTUP";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "test_http::startup_selects_tls_provider_before_dispatch",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
    // The test arguments take the usage-error path without opening any sockets.
    assert_eq!(crate::main(), std::process::ExitCode::FAILURE);
    let provider = rustls::crypto::CryptoProvider::get_default().expect("startup TLS provider");
    rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap();
}
