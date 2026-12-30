use crate::{router, App};
use axum::{
    body::{to_bytes, Body},
    http::{HeaderMap, Method, Request, StatusCode},
};
use serde_json::{json, Value};
use tower::ServiceExt;

#[tokio::test]
async fn port_errors_precede_application_initialization() {
    let occupied = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let port = occupied.local_addr().unwrap().port().to_string();
    for (input, expected) in [("65536", "parse_port"), (port.as_str(), "bind_listener")] {
        // Loading this application before binding would report read_config instead.
        let env = crate::Settings::from([
            ("PORT".into(), input.into()),
            ("APP_CONFIG_PATH".into(), "missing-before-bind.json".into()),
        ]);
        assert_eq!(crate::serve(env).await, Err(expected));
    }
}

async fn host_cycle(fail_build: bool) {
    use std::{sync::Arc, time::Duration};
    use summer::{
        event::{AppBuiltEvent, AppEventSubscriber},
        plugin::ComponentRegistry,
    };
    use tokio::{net::TcpListener, sync::oneshot};

    // Keep one loopback endpoint reserved and silent so no local database can be touched.
    let database = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings = crate::Settings::from([(
        "MONGODB_URI".into(),
        format!("mongodb://{}/host_test", database.local_addr().unwrap()),
    )]);
    let app = crate::Application::new(crate::auth::tests::defaults(), &settings)
        .await
        .unwrap();
    let mut portal = summer::App::new();
    portal.use_config_str(include_str!("../config/app.toml"));
    let expected = Arc::downgrade(&app);
    portal.listen_app::<AppBuiltEvent, _, _>(move |_, runtime| {
        let registered = runtime.get_component::<App>().unwrap();
        assert!(Arc::ptr_eq(&registered, &expected.upgrade().unwrap()));
        assert!(runtime.has_component::<axum::Router>());
        async move {
            if fail_build {
                return Err(std::io::Error::other("injected build failure").into());
            }
            Ok(())
        }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = crate::host(listener, app.clone(), portal, async {
        stopped.await.unwrap();
    });
    let client = async {
        if !fail_build {
            let response = reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .get(format!("http://{address}/api/app"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.json::<Value>().await.unwrap()["name"], "Studio");
            stop.send(()).unwrap();
        }
    };
    let ((result, ()), logs) = tokio::time::timeout(
        Duration::from_secs(12),
        crate::logging::tests::capture(async { tokio::join!(server, client) }),
    )
    .await
    .expect("host did not finish");
    assert_eq!(
        result,
        if fail_build {
            Err("initialize_runtime")
        } else {
            Ok(())
        }
    );
    for event in ["service_listening", "zenodo_retry_worker_started"] {
        assert_eq!(
            logs.iter()
                .filter(|line| line["fields"]["event"] == event)
                .count(),
            usize::from(!fail_build),
            "{event}"
        );
    }
    assert_eq!(*app.public_stream_shutdown.borrow(), !fail_build);
    assert!(!app.leaderboard.is_alive());
    assert!(!app.catalog_taxonomy.is_alive());
    assert!(!app.hot_problems.is_alive());
    assert!(!app.research_board.is_alive());
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn host_stops_snapshot_actors_after_summer_build_failure() {
    host_cycle(true).await;
}

#[tokio::test]
async fn host_serves_registered_application_then_stops_workers_and_listener() {
    host_cycle(false).await;
}

#[tokio::test]
async fn restart_waits_for_an_upgrade_registered_during_http_shutdown() {
    late_upgrade(false).await;
}

#[tokio::test]
async fn restart_budget_starts_at_the_signal_even_for_a_late_silent_upgrade() {
    tokio::time::timeout(std::time::Duration::from_millis(3750), late_upgrade(true))
        .await
        .expect("HTTP completion restarted the WebSocket drain budget");
}

async fn late_upgrade(silent: bool) {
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
            if silent {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            crate::live::Feed::default().upgrade(
                ws,
                &Arc::new(Semaphore::new(1)),
                &signal,
                Duration::ZERO,
            )
        }),
    );
    let (mark, started) = tokio::sync::oneshot::channel();
    let mut server = tokio::spawn(async move {
        crate::serve_http(listener, routes, &streams, async move {
            stopping.notified().await;
            mark.send(tokio::time::Instant::now()).unwrap();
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
    if silent {
        // Keep the reply queued past the remaining second of the group's drain budget.
        server.await.unwrap();
        assert!(started.await.unwrap().elapsed() >= Duration::from_secs(3));
        socket.flush().await.unwrap();
        assert!(socket.next().await.is_none());
    } else {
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

#[test]
fn outbound_http_trusts_private_ca_only_in_lab() {
    use rustls::{
        client::{danger::ServerCertVerifier, WebPkiServerVerifier},
        pki_types::{pem::PemObject, CertificateDer, UnixTime},
    };

    // Scope the simulated lab mount to a fresh process. Other tests also open TLS clients.
    const CHILD: &str = "L4H_TEST_OUTBOUND_ROOTS";
    if std::env::var_os(CHILD).is_none() {
        let ca = tempfile::NamedTempFile::new().unwrap();
        let leaf = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        std::fs::write(ca.path(), leaf.cert.pem()).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "test_http::outbound_http_trusts_private_ca_only_in_lab",
            ])
            .env(CHILD, "1")
            .env("SSL_CERT_FILE", ca.path())
            .env_remove("SSL_CERT_DIR")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let roots = crate::outbound_roots();
    assert!(roots.roots.starts_with(webpki_roots::TLS_SERVER_ROOTS));
    let leaf = CertificateDer::from_pem_file(std::env::var_os("SSL_CERT_FILE").unwrap()).unwrap();
    let verifier = WebPkiServerVerifier::builder_with_provider(
        roots.into(),
        rustls::crypto::aws_lc_rs::default_provider().into(),
    )
    .build()
    .unwrap();
    for (name, expected) in [
        ("localhost", cfg!(feature = "lab-ca")),
        ("other.test", false),
    ] {
        let result = verifier.verify_server_cert(
            &leaf,
            &[],
            &name.try_into().unwrap(),
            &[],
            UnixTime::now(),
        );
        assert_eq!(result.is_ok(), expected, "{name} {result:?}");
    }
}
