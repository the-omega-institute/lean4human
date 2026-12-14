use super::*;
use axum::{body::Body, routing::get, Router};
use opentelemetry_sdk::{
    error::OTelSdkResult,
    metrics::{data::ResourceMetrics, exporter::PushMetricExporter, Temporality},
};
use std::sync::Arc;
use summer::tracing::instrument::WithSubscriber as _;
use tower::ServiceExt as _;
use tracing_subscriber::layer::SubscriberExt as _;

const SECRET: &str = "s3cr3t-value";

fn settings(pairs: &[(&str, &str)]) -> crate::Settings {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn without_an_endpoint_every_signal_stays_off() {
    let signals = Signals::from_env(&settings(&[
        ("OTEL_METRICS_EXPORTER", "otlp"),
        ("OTEL_LOGS_EXPORTER", "otlp"),
        ("OTEL_SERVICE_NAME", "api"),
    ]));
    assert_eq!(signals, Signals::default());
    let telemetry = Telemetry::build(signals, &Export::Environment);
    assert!(telemetry.metrics.is_none() && telemetry.logs.is_none() && telemetry.traces.is_none());
    assert!(!traces_enabled());
}

#[test]
fn platform_settings_enable_metrics_and_logs_but_not_traces() {
    let platform = [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://collector:4318"),
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
        ("OTEL_METRICS_EXPORTER", "otlp"),
        ("OTEL_LOGS_EXPORTER", "otlp"),
        ("OTEL_TRACES_EXPORTER", "none"),
    ];
    let signals = Signals::from_env(&settings(&platform));
    assert_eq!(
        signals,
        Signals {
            metrics: true,
            logs: true,
            traces: false
        }
    );
    let mut granted = platform.to_vec();
    granted[4] = ("OTEL_TRACES_EXPORTER", "otlp");
    assert!(Signals::from_env(&settings(&granted)).traces);
    let mut disabled = platform.to_vec();
    disabled.push(("OTEL_SDK_DISABLED", "TRUE"));
    assert_eq!(Signals::from_env(&settings(&disabled)), Signals::default());
}

#[test]
fn signal_rules_cover_unset_lists_and_signal_endpoints() {
    assert!(signal_enabled(None, None, None, Some("http://c:4318")));
    assert!(signal_enabled(
        None,
        Some("console, otlp"),
        Some("http://c/v1/traces"),
        None
    ));
    assert!(!signal_enabled(
        None,
        Some("none"),
        None,
        Some("http://c:4318")
    ));
    assert!(!signal_enabled(None, Some("otlp"), Some(" "), Some("")));
    assert!(!signal_enabled(
        Some("true"),
        Some("otlp"),
        None,
        Some("http://c:4318")
    ));
    assert!(signal_enabled(
        Some("false"),
        Some("otlp"),
        None,
        Some("http://c:4318")
    ));
}

#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<String>>>);

impl PushMetricExporter for Captured {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        self.0.lock().unwrap().push(format!("{metrics:?}"));
        Ok(())
    }
    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }
    fn shutdown_with_timeout(&self, _: Duration) -> OTelSdkResult {
        Ok(())
    }
    fn temporality(&self) -> Temporality {
        Temporality::Cumulative
    }
}

fn sensitive_request(uri: &str) -> axum::http::Request<Body> {
    axum::http::Request::builder()
        .uri(uri)
        .header("authorization", format!("Bearer {SECRET}"))
        .header("cookie", format!("session={SECRET}"))
        .header(crate::auth::IDENTITY_HEADER, SECRET)
        .header(crate::auth::DELEGATION_HEADER, SECRET)
        .body(Body::empty())
        .unwrap()
}

fn routes(http: Http) -> Router {
    Router::new()
        .route("/api/v1/problems/{problemId}", get(|| async { "ok" }))
        .layer(axum::middleware::from_fn_with_state(http, super::http))
}

#[tokio::test]
async fn request_metrics_use_the_route_template_and_no_request_data() {
    let exporter = Captured::default();
    let provider = SdkMeterProvider::builder()
        .with_periodic_exporter(exporter.clone())
        .build();
    let instruments: &'static Instruments =
        Box::leak(Box::new(Instruments::new(&provider.meter(SCOPE))));
    let uri = format!("/api/v1/problems/{SECRET}?email=someone%40example.org&token={SECRET}");
    let response = routes(Http {
        traces: false,
        instruments,
    })
    .oneshot(sensitive_request(&uri))
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    let unmatched = routes(Http {
        traces: false,
        instruments,
    })
    .oneshot(sensitive_request(&format!("/{SECRET}")))
    .await
    .unwrap();
    assert_eq!(unmatched.status(), 404);
    provider.force_flush().unwrap();
    let exported = exporter.0.lock().unwrap().join("\n");
    assert!(
        exported.contains("http.server.request.duration"),
        "{exported}"
    );
    assert!(exported.contains("http.server.active_requests"));
    assert!(exported.contains("\"/api/v1/problems/{problemId}\""));
    assert!(exported.contains("\"unmatched\""));
    assert!(exported.contains("http.response.status_code"));
    for leaked in [
        SECRET,
        "someone",
        "example.org",
        "email",
        "token",
        "Bearer",
        "session",
    ] {
        assert!(!exported.contains(leaked), "{leaked} in {exported}");
    }
    provider.shutdown().unwrap();
}

/// Records every span field name and value a trace layer would receive.
#[derive(Clone, Default)]
struct SpanFields(Arc<std::sync::Mutex<Vec<(String, String)>>>);

impl field::Visit for SpanFields {
    fn record_debug(&mut self, field: &field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .lock()
            .unwrap()
            .push((field.name().to_owned(), format!("{value:?}")));
    }
}

impl<S: tracing::Subscriber> Layer<S> for SpanFields {
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        _: &tracing::span::Id,
        _: Context<'_, S>,
    ) {
        attrs.record(&mut self.clone());
    }
    fn on_record(
        &self,
        _: &tracing::span::Id,
        values: &tracing::span::Record<'_>,
        _: Context<'_, S>,
    ) {
        values.record(&mut self.clone());
    }
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        event.record(&mut self.clone());
    }
}

#[tokio::test]
async fn request_spans_carry_only_method_route_and_status() {
    let fields = SpanFields::default();
    let subscriber = tracing_subscriber::registry().with(SpansOnly(fields.clone()));
    let uri = format!("/api/v1/problems/{SECRET}?token={SECRET}");
    let response = routes(Http {
        traces: true,
        instruments: instruments(),
    })
    .oneshot(sensitive_request(&uri))
    .with_subscriber(subscriber)
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    let fields = fields.0.lock().unwrap().clone();
    let names: Vec<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "otel.name",
            "otel.kind",
            "http.request.method",
            "http.route",
            "trace_id",
            "http.response.status_code"
        ]
    );
    assert!(fields.contains(&(
        "http.route".into(),
        "\"/api/v1/problems/{problemId}\"".into()
    )));
    for (_, value) in &fields {
        assert!(!value.contains(SECRET), "{value}");
    }
}

#[test]
fn only_allowlisted_application_events_reach_the_log_bridge() {
    let seen = SpanFields::default();
    let subscriber = tracing_subscriber::registry().with(LogBridge(seen.clone()));
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(
            event = "operation_timing",
            operation = "x",
            outcome = "ok",
            duration_ms = 1.0
        );
        tracing::warn!(
            event = "github_request_failed",
            endpoint = "/repos/someone/private",
            failure = "timeout"
        );
        tracing::warn!(
            event = "problem_provisioning_failed",
            problem_id = "p1",
            path = "secret/file.lean"
        );
        tracing::error!(
            event = "publisher_completion_recovery_failed",
            code = SECRET
        );
        tracing::info!(token = SECRET, "message {SECRET}");
        tracing::info!(target: "reqwest", event = "operation_timing", code = SECRET);
    });
    let seen = seen.0.lock().unwrap().clone();
    assert_eq!(
        seen,
        [
            ("event".into(), "\"operation_timing\"".into()),
            ("operation".into(), "\"x\"".into()),
            ("outcome".into(), "\"ok\"".into()),
            ("duration_ms".into(), "1.0".into()),
        ]
    );
}

/// A collector that accepts connections, reports each request path and never answers.
struct StalledCollector {
    endpoint: String,
    paths: std::sync::mpsc::Receiver<String>,
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl StalledCollector {
    fn start() -> Self {
        use std::io::{BufRead as _, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (sender, paths) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut held = Vec::new();
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let mut line = String::new();
                        let _ = BufReader::new(&stream).read_line(&mut line);
                        if let Some(path) = line.split_whitespace().nth(1) {
                            let _ = sender.send(path.to_owned());
                        }
                        held.push(stream);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self {
            endpoint,
            paths,
            stop,
            thread,
        }
    }

    /// Waits until every path has been requested at least once.
    fn await_contact(&self, expected: &[&str], deadline: Instant) -> Vec<String> {
        let mut seen = Vec::new();
        while !expected.iter().all(|path| seen.iter().any(|s| s == path)) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.paths.recv_timeout(left) {
                Ok(path) => seen.push(path),
                Err(_) => panic!("collector saw only {seen:?}, expected {expected:?}"),
            }
        }
        seen
    }

    fn close(self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unresponsive_collector_never_blocks_recording() {
    let collector = StalledCollector::start();
    let telemetry = Telemetry::build(
        Signals {
            metrics: true,
            logs: true,
            traces: true,
        },
        &Export::Fixed {
            endpoint: collector.endpoint.clone(),
            timeout: Duration::from_millis(200),
        },
    );
    let logs = telemetry.logs.as_ref().unwrap();
    let tracer = telemetry.traces.as_ref().unwrap().tracer(SCOPE);
    let subscriber = tracing_subscriber::registry()
        .with(LogBridge(
            opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge::new(logs),
        ))
        .with(SpansOnly(
            tracing_opentelemetry::layer().with_tracer(tracer),
        ));
    let meter = telemetry.metrics.as_ref().unwrap().meter(SCOPE);
    let instruments = Instruments::new(&meter);
    let started = Instant::now();
    tracing::subscriber::with_default(subscriber, || {
        for _ in 0..20_000 {
            let _span = tracing::info_span!("http.server.request").entered();
            tracing::info!(
                event = "operation_timing",
                operation = "load",
                outcome = "ok"
            );
            instruments
                .http_duration
                .record(0.01, &http_attributes("GET", "/api/app", 200));
        }
    });
    let recorded = started.elapsed();
    assert!(
        recorded < Duration::from_secs(2),
        "recording waited for the exporter: {recorded:?}"
    );
    // The batch exporters reached the stalled collector while recording continued.
    collector.await_contact(
        &["/v1/logs", "/v1/traces"],
        Instant::now() + Duration::from_secs(15),
    );
    let stopping = Instant::now();
    telemetry.shutdown().await;
    assert!(stopping.elapsed() < Duration::from_secs(20));
    // Shutdown exported the final metrics to the same collector.
    collector.await_contact(&["/v1/metrics"], Instant::now() + Duration::from_secs(5));
    collector.close();
}

#[test]
fn database_labels_are_bounded_names_never_arguments() {
    use mongodb::bson::doc;
    let find = doc! {"find": "proofProblems", "filter": {"email": SECRET}};
    assert_eq!(command_collection("find", &find), Some("proofProblems"));
    let more = doc! {"getMore": 42_i64, "collection": "threads"};
    assert_eq!(command_collection("getMore", &more), Some("threads"));
    assert_eq!(command_collection("ping", &doc! {"ping": 1}), None);
    assert_eq!(mongo_operation("find"), "find");
    assert_eq!(mongo_operation(SECRET), "_OTHER");

    let mut commands = MongoCommands::default();
    commands.start(1, Some("proofProblems"));
    commands.start(2, Some("bad name/with spaces"));
    assert_eq!(
        commands.inflight.get(&1).map(|c| &**c),
        Some("proofProblems")
    );
    assert!(!commands.inflight.contains_key(&2));
    for n in 0..100 {
        commands.start(10 + n, Some(&format!("c{n}")));
    }
    assert_eq!(commands.collections.len(), MAX_COLLECTIONS);
    assert_eq!(commands.inflight.get(&109).map(|c| &**c), Some("_OTHER"));

    let mut cmd = redis::cmd("set");
    cmd.arg(SECRET).arg(SECRET);
    assert_eq!(redis_command(&cmd), "SET");
    assert_eq!(redis_command(&redis::cmd(SECRET)), "_OTHER");
}
