//! OpenTelemetry metrics and traces, configured only from the standard `OTEL_*` environment.
//! Logs are not exported over OTLP; they stay on stdout.
//!
//! Without an OTLP endpoint every signal stays disabled: no exporter, background thread or span
//! is created, and the instruments below record into the no-op global meter.
use axum::{
    extract::{MatchedPath, Request, State},
    middleware::Next,
    response::Response,
};
use opentelemetry::{
    metrics::{Histogram, Meter, MeterProvider as _, ObservableGauge, UpDownCounter},
    trace::{TraceContextExt as _, TracerProvider as _},
    KeyValue,
};
use opentelemetry_otlp::{MetricExporter, Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{metrics::SdkMeterProvider, trace::SdkTracerProvider};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use summer::tracing::{self, field, Instrument as _, Span};
use tracing_subscriber::{filter::filter_fn, layer::Context, registry::LookupSpan, Layer};

const SCOPE: &str = "lean4human-api";
/// The longest the API waits for the final telemetry export when it stops.
const SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);
/// Seconds. The semantic-convention advice for `http.server.request.duration`, reused for every
/// duration histogram so all replicas export identical buckets.
const DURATION_BUCKETS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0,
];
/// Bounds the label sets that come from data the API does not choose itself.
const MAX_COLLECTIONS: usize = 64;
const MAX_INFLIGHT_COMMANDS: usize = 4096;

static TRACES: AtomicBool = AtomicBool::new(false);
static METRICS: AtomicBool = AtomicBool::new(false);
static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();
static GAUGES: Gauges = Gauges {
    websocket: OnceLock::new(),
    dispatch_queue: AtomicI64::new(0),
    rate_limit: Mutex::new(Vec::new()),
};

/// Which signals export over OTLP. Logs are never one of them: `OTEL_LOGS_EXPORTER` is ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Signals {
    pub(crate) metrics: bool,
    pub(crate) traces: bool,
}

impl Signals {
    // verus-boundary 80f652e45bc2952c82a4adf33953ad3bcf9b39fbbf1eba2f83d3fe5267e55dad Reads the standard OTEL_* settings and applies signal_enabled to each signal.
    pub(crate) fn from_env(env: &crate::Settings) -> Self {
        let get = |name: &str| env.get(name).map(String::as_str);
        let enabled = |signal: &str| {
            signal_enabled(
                get("OTEL_SDK_DISABLED"),
                get(&format!("OTEL_{signal}_EXPORTER")),
                get(&format!("OTEL_EXPORTER_OTLP_{signal}_ENDPOINT")),
                get("OTEL_EXPORTER_OTLP_ENDPOINT"),
            )
        };
        Self {
            metrics: enabled("METRICS"),
            traces: enabled("TRACES"),
        }
    }
}

/// A signal exports only when the SDK is not disabled, its exporter list names `otlp` (the
/// specification default when unset) and an OTLP endpoint is configured for it.
// verus-boundary 9bc9e91fe33511579f8cb748dec926a288f91699f7e6c52f1e5d44ae1ba0c0f5 Compares the OTEL_SDK_DISABLED, OTEL_*_EXPORTER and OTLP endpoint settings for one signal.
pub(crate) fn signal_enabled(
    sdk_disabled: Option<&str>,
    exporter: Option<&str>,
    signal_endpoint: Option<&str>,
    endpoint: Option<&str>,
) -> bool {
    let present = |value: Option<&str>| value.is_some_and(|v| !v.trim().is_empty());
    !sdk_disabled.is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        && exporter.is_none_or(|list| list.split(',').any(|v| v.trim() == "otlp"))
        && (present(signal_endpoint) || present(endpoint))
}

/// Where exporters send data. Production leaves every exporter setting to the SDK, which reads
/// the endpoint, headers, timeout and batch limits from the process environment.
pub(crate) enum Export {
    Environment,
    #[cfg(test)]
    Fixed {
        endpoint: String,
        timeout: Duration,
    },
}

impl Export {
    // verus-boundary d07764672dde6a3c1b925b7f168b9972fd08257bd4640c8a4a8f9262f6df7937 Applies the OTLP HTTP protobuf transport and, in tests only, a fixed endpoint and timeout.
    fn configure<B: WithExportConfig>(&self, builder: B, _path: &str) -> B {
        let builder = builder.with_protocol(Protocol::HttpBinary);
        match self {
            Export::Environment => builder,
            #[cfg(test)]
            Export::Fixed { endpoint, timeout } => builder
                .with_endpoint(format!("{endpoint}{_path}"))
                .with_timeout(*timeout),
        }
    }
}

/// The SDK providers for the enabled signals. Keep it until shutdown.
#[derive(Default)]
pub(crate) struct Telemetry {
    pub(crate) metrics: Option<SdkMeterProvider>,
    pub(crate) traces: Option<SdkTracerProvider>,
}

impl Telemetry {
    /// Builds the enabled providers. A signal whose exporter cannot be built stays disabled.
    // verus-boundary 0d0ed2e05230f5aae9dab1eb1326c256c8156318b7ecccefc621ae4184199047 Builds the OTLP exporters and SDK providers for the selected signals, keeping the SDK's environment resource.
    pub(crate) fn build(signals: Signals, export: &Export) -> Self {
        let unavailable = |signal: &'static str| {
            tracing::warn!(event = "telemetry_exporter_unavailable", signal);
        };
        let metrics = signals
            .metrics
            .then(|| export.configure(MetricExporter::builder().with_http(), "/v1/metrics"))
            .and_then(|builder| builder.build().inspect_err(|_| unavailable("metrics")).ok())
            .map(|exporter| {
                SdkMeterProvider::builder()
                    .with_periodic_exporter(exporter)
                    .build()
            });
        let traces = signals
            .traces
            .then(|| export.configure(SpanExporter::builder().with_http(), "/v1/traces"))
            .and_then(|builder| builder.build().inspect_err(|_| unavailable("traces")).ok())
            .map(|exporter| {
                SdkTracerProvider::builder()
                    .with_batch_exporter(exporter)
                    .build()
            });
        Self { metrics, traces }
    }

    /// Starts the signals selected by the environment and adds their tracing layers to Summer.
    /// Call once, before the Summer application is built.
    // verus-boundary 07673047bc5944f50b8fba5d167a5d3123c3ef67e385724cff1be610f81e2c11 Installs the built providers as the global meter provider and as Summer tracing layers.
    pub(crate) fn start(env: &crate::Settings, portal: &mut summer::app::AppBuilder) -> Self {
        let telemetry = Self::build(Signals::from_env(env), &Export::Environment);
        if let Some(provider) = &telemetry.metrics {
            opentelemetry::global::set_meter_provider(provider.clone());
            METRICS.store(true, Ordering::Relaxed);
            let instruments = instruments();
            *instruments.gauges.lock().unwrap() = observe_gauges(&provider.meter(SCOPE));
        }
        if let Some(provider) = &telemetry.traces {
            TRACES.store(true, Ordering::Relaxed);
            portal.add_layer(trace_layer(provider));
        }
        telemetry
    }

    /// Flushes and stops every provider so the last batch is exported before the process exits.
    /// Waits at most `SHUTDOWN_BUDGET` in total, well inside the pod's termination grace period;
    /// an export still running after that is abandoned with the process.
    // verus-boundary fc843694d233ae0672360d8b9792be30f1af739f492f77718fad7b07b8ad970d Runs the blocking SDK shutdown of each provider on a Tokio blocking thread.
    pub(crate) async fn shutdown(self) {
        self.shutdown_within(SHUTDOWN_BUDGET).await;
    }

    // verus-boundary 012401ccc9d89ec69195071741953ad12970a70553aa2db8157e9718c9495c9f Runs the blocking SDK shutdown of each provider on a Tokio blocking thread and stops waiting after the budget.
    async fn shutdown_within(self, budget: Duration) {
        if self.metrics.is_none() && self.traces.is_none() {
            return;
        }
        // A plain thread, not Tokio's blocking pool: the runtime waits for blocking tasks when it
        // stops, but not for this thread, so an export stuck past the budget never delays exit.
        let (done, stopped) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("telemetry-shutdown".into())
            .spawn(move || {
                if let Some(provider) = self.traces {
                    let _ = provider.shutdown_with_timeout(budget);
                }
                if let Some(provider) = self.metrics {
                    // The SDK ignores this timeout for metrics, so the wait below is the bound.
                    let _ = provider.shutdown_with_timeout(budget);
                }
                let _ = done.send(());
            });
        if spawned.is_err() || tokio::time::timeout(budget, stopped).await.is_err() {
            tracing::warn!(event = "telemetry_shutdown_timed_out");
        }
    }
}

/// The exporting trace layer. Only this crate's spans reach it: dependency spans, such as
/// peer-to-peer connection or HTTP library spans with addresses and request URIs, never do.
// verus-boundary 8795d11410568e0e7ba0a3cf59e35b981b20ef8a6aed84fdb93d0dcccb330c2b Builds the span-only OpenTelemetry layer filtered to this crate's span targets.
pub(crate) fn trace_layer<S>(provider: &SdkTracerProvider) -> impl Layer<S> + Send + Sync + 'static
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a> + Send + Sync,
{
    SpansOnly(tracing_opentelemetry::layer().with_tracer(provider.tracer(SCOPE)))
        .with_filter(filter_fn(|meta| own_target(meta.target())))
}

/// Whether a span target belongs to this crate: exactly its name, or a module path under it.
/// A bare prefix is not enough, so a dependency named like this crate plus a suffix never matches.
// verus-boundary 0000000000000000000000000000000000000000000000000000000000000000 Compares a span target with this crate name exactly or as the name followed by "::".
fn own_target(target: &str) -> bool {
    target
        .strip_prefix(env!("CARGO_CRATE_NAME"))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// Whether request and client spans are created. False until a trace exporter starts.
// verus-boundary d4805fe08dec60c9100af2c03bc1b0335916f3b3bdfaa79f1a2aaf2dcc02ba63 Reads the process-wide flag set when the trace provider starts.
pub(crate) fn traces_enabled() -> bool {
    TRACES.load(Ordering::Relaxed)
}

pub(crate) struct Instruments {
    http_duration: Histogram<f64>,
    http_active: UpDownCounter<i64>,
    operation_duration: Histogram<f64>,
    db_duration: Histogram<f64>,
    github_duration: Histogram<f64>,
    gauges: Mutex<Vec<ObservableGauge<i64>>>,
}

impl Instruments {
    // verus-boundary da453ac0172c437397b78ec4549338245b8bf96c3eed12ddd3eb6c23e387dcb8 Creates the OpenTelemetry instruments on the supplied meter.
    pub(crate) fn new(meter: &Meter) -> Self {
        let histogram = |name: &'static str, description: &'static str| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_description(description)
                .with_boundaries(DURATION_BUCKETS.to_vec())
                .build()
        };
        Self {
            http_duration: histogram(
                "http.server.request.duration",
                "Duration of HTTP server requests.",
            ),
            http_active: meter
                .i64_up_down_counter("http.server.active_requests")
                .with_unit("{request}")
                .with_description("Number of active HTTP server requests.")
                .build(),
            operation_duration: histogram(
                "lean4human.operation.duration",
                "Duration of named internal operations.",
            ),
            db_duration: histogram(
                "db.client.operation.duration",
                "Duration of database client operations.",
            ),
            github_duration: histogram(
                "http.client.request.duration",
                "Duration of outbound GitHub API requests.",
            ),
            gauges: Mutex::new(Vec::new()),
        }
    }
}

// verus-boundary e05ef5692f1738e46a4481a8d3a6c6fabfa34af7d659528f98e464b1d9220b34 Returns the process instruments, created from the global meter provider on first use.
fn instruments() -> &'static Instruments {
    INSTRUMENTS.get_or_init(|| Instruments::new(&opentelemetry::global::meter(SCOPE)))
}

struct Gauges {
    websocket: OnceLock<(Arc<tokio::sync::Semaphore>, usize)>,
    dispatch_queue: AtomicI64,
    rate_limit: Mutex<Vec<(String, i64)>>,
}

// verus-boundary 924206ea3ee36483e7ce42d9f9508b162e508687eea41de36c97456729caff89 Registers OpenTelemetry gauge callbacks that read the shared WebSocket, dispatch and GitHub quota values.
fn observe_gauges(meter: &Meter) -> Vec<ObservableGauge<i64>> {
    vec![
        meter
            .i64_observable_gauge("lean4human.websocket.active_connections")
            .with_unit("{connection}")
            .with_description("Open live WebSocket connections on this replica.")
            .with_callback(|observer| {
                if let Some((slots, total)) = GAUGES.websocket.get() {
                    let open = total.saturating_sub(slots.available_permits());
                    observer.observe(open as i64, &[]);
                }
            })
            .build(),
        meter
            .i64_observable_gauge("lean4human.paper_dispatch.queue.depth")
            .with_unit("{account}")
            .with_description("Accounts waiting for a paper dispatch worker on this replica.")
            .with_callback(|observer| {
                observer.observe(GAUGES.dispatch_queue.load(Ordering::Relaxed), &[]);
            })
            .build(),
        meter
            .i64_observable_gauge("lean4human.github.rate_limit.remaining")
            .with_unit("{request}")
            .with_description("Latest GitHub API quota remaining for the installation credential.")
            .with_callback(|observer| {
                for (resource, remaining) in GAUGES.rate_limit.lock().unwrap().iter() {
                    observer.observe(
                        *remaining,
                        &[KeyValue::new(
                            "github.rate_limit.resource",
                            resource.clone(),
                        )],
                    );
                }
            })
            .build(),
    ]
}

/// Lets the WebSocket gauge read open connections from the shared connection semaphore.
// verus-boundary 11414a4c7023cc1a68d166ebbe883ff280e046b602ee5008272ecb0a023ad03f Stores the live connection semaphore and its capacity for the gauge callback.
pub(crate) fn watch_websockets(slots: Arc<tokio::sync::Semaphore>, total: usize) {
    let _ = GAUGES.websocket.set((slots, total));
}

// verus-boundary 8c070b62451f0a9d68bb8106daffd380e74a09bdb5f488575e3142ea1541e122 Stores the dispatch queue length for the gauge callback.
pub(crate) fn dispatch_queue_depth(depth: usize) {
    GAUGES
        .dispatch_queue
        .store(i64::try_from(depth).unwrap_or(i64::MAX), Ordering::Relaxed);
}

/// The `http.request.method` value: a known method or `_OTHER`, never caller-chosen text.
// verus-boundary 1b6a1dcad1598fe9df3721ce527dbeb9c106cc57934834c4edb799fca15da217 Maps an HTTP method to the bounded semantic-convention set.
pub(crate) fn method_label(method: &axum::http::Method) -> &'static str {
    match method.as_str() {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "DELETE" => "DELETE",
        "PATCH" => "PATCH",
        "OPTIONS" => "OPTIONS",
        "CONNECT" => "CONNECT",
        "TRACE" => "TRACE",
        _ => "_OTHER",
    }
}

/// Request metric attributes. The route is Axum's matched template, so IDs in the path, the
/// query string and every header stay out of the label set.
// verus-boundary 99aaa26cf18fc8e7d19ce6cef2b8121e3385cb417ec9dbc7c7021f603238c692 Assembles the semantic-convention attributes from the route template, method and status.
pub(crate) fn http_attributes(method: &'static str, route: &str, status: u16) -> [KeyValue; 3] {
    [
        KeyValue::new("http.request.method", method),
        KeyValue::new("http.route", route.to_owned()),
        KeyValue::new("http.response.status_code", i64::from(status)),
    ]
}

/// Middleware state: the instruments and whether request spans are created.
#[derive(Clone, Copy)]
pub(crate) struct Http {
    pub(crate) traces: bool,
    pub(crate) instruments: &'static Instruments,
}

impl Http {
    // verus-boundary c98352ca1f6bef412329088262669e758cfd41b7b3f062589dc8e8ced560242e Reads the process instruments and trace flag for the HTTP middleware.
    pub(crate) fn current() -> Self {
        Self {
            traces: traces_enabled(),
            instruments: instruments(),
        }
    }
}

struct Active(&'static Instruments, [KeyValue; 1]);

impl Drop for Active {
    // verus-boundary bb78c458ceeade5de1c39a516f560743c98072ae58a1f29597cf4427eddaf3b1 Decrements the active request counter when the request completes or is cancelled.
    fn drop(&mut self) {
        self.0.http_active.add(-1, &self.1);
    }
}

/// Records request duration and active requests, and opens one server span per request when
/// traces are enabled. Reads only the method, the matched route template and the status code.
// verus-boundary babf389f58dce29a78db39a4b780e07e44bd627f2c82e53b876d6ec377b7e96b Measures the Axum request, records the OpenTelemetry instruments and wraps the handler in a server span.
pub(crate) async fn http(State(http): State<Http>, request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = method_label(request.method());
    let route = request.extensions().get::<MatchedPath>().cloned();
    let route = route.as_ref().map_or("unmatched", MatchedPath::as_str);
    let active = [KeyValue::new("http.request.method", method)];
    http.instruments.http_active.add(1, &active);
    let _active = Active(http.instruments, active);
    let span = if http.traces {
        tracing::info_span!(
            "http.server.request",
            otel.name = format!("{method} {route}"),
            otel.kind = "server",
            http.request.method = method,
            http.route = route,
            http.response.status_code = field::Empty,
            trace_id = field::Empty,
        )
    } else {
        Span::none()
    };
    let response = async {
        if http.traces {
            let trace_id = opentelemetry::Context::current()
                .span()
                .span_context()
                .trace_id();
            Span::current().record("trace_id", field::display(trace_id));
        }
        next.run(request).await
    }
    .instrument(span.clone())
    .await;
    let status = response.status().as_u16();
    span.record("http.response.status_code", status);
    http.instruments.http_duration.record(
        started.elapsed().as_secs_f64(),
        &http_attributes(method, route, status),
    );
    response
}

/// Records an operation timed by `logging::operation_timing`. Callers pass static names.
// verus-boundary d30f54450baa53e7d396a3bb4426f8d3e126b2c63462c39bde8b77c03c4be5ae Records the operation duration histogram with its static operation and outcome names.
pub(crate) fn operation(operation: &'static str, outcome: &'static str, elapsed: Duration) {
    instruments().operation_duration.record(
        elapsed.as_secs_f64(),
        &[
            KeyValue::new("lean4human.operation", operation),
            KeyValue::new("lean4human.outcome", outcome),
        ],
    );
}

/// A child span for a Redis command, or a disabled span when traces are off.
// verus-boundary 1eeb96725d1d0b9fbd3669ea455918c0f3fdbfa2bfdce31ebb9ccf259c53acb3 Creates a database client span with the static command name when traces are enabled.
pub(crate) fn redis_span(operation: &'static str) -> Span {
    if traces_enabled() {
        tracing::info_span!(
            "db.client",
            otel.name = format!("redis {operation}"),
            otel.kind = "client",
            db.system.name = "redis",
            db.operation.name = operation,
        )
    } else {
        Span::none()
    }
}

/// A child span for a GitHub API request, or a disabled span when traces are off.
// verus-boundary 0938a3fc4654fd2794f59ee701137767a020aa714d10edf5b423abd86cfa2199 Creates an HTTP client span with the method and static operation name when traces are enabled.
pub(crate) fn github_span(method: &axum::http::Method, operation: &'static str) -> Span {
    if traces_enabled() {
        let method = method_label(method);
        tracing::info_span!(
            "http.client.request",
            otel.name = format!("{method} {operation}"),
            otel.kind = "client",
            http.request.method = method,
            server.address = "api.github.com",
            lean4human.github.operation = operation,
        )
    } else {
        Span::none()
    }
}

/// A Redis command name such as `GET` or `EVAL`. Keys and arguments are never read.
// verus-boundary 489a030d663a11ab289c84f726c62950e5ae68f3a893f29dd4e0bedc809cd736 Reads the first Redis argument and keeps it only when it looks like a command name.
pub(crate) fn redis_command(cmd: &redis::Cmd) -> &'static str {
    const KNOWN: [&str; 24] = [
        "DEL", "EVAL", "EVALSHA", "EXISTS", "EXPIRE", "GET", "HGET", "HGETALL", "HSET", "INCR",
        "INCRBY", "MGET", "PEXPIRE", "PING", "PUBLISH", "SADD", "SET", "SMEMBERS", "SREM", "XADD",
        "XRANGE", "ZADD", "ZRANGE", "ZREM",
    ];
    let first = match cmd.args_iter().next() {
        Some(redis::Arg::Simple(bytes)) => bytes,
        _ => return "_OTHER",
    };
    KNOWN
        .iter()
        .find(|name| name.as_bytes().eq_ignore_ascii_case(first))
        .copied()
        .unwrap_or("_OTHER")
}

/// Records one Redis command made through the shared connection manager.
// verus-boundary d0ab3c683b13baf43bb90ce91774d7c67530912250280bc7033c132fd2f620e8 Records the database client histogram for a Redis command and its error flag.
pub(crate) fn redis(operation: &'static str, failed: bool, elapsed: Duration) {
    let mut attributes = vec![
        KeyValue::new("db.system.name", "redis"),
        KeyValue::new("db.operation.name", operation),
    ];
    if failed {
        attributes.push(KeyValue::new("error.type", "redis"));
    }
    instruments()
        .db_duration
        .record(elapsed.as_secs_f64(), &attributes);
}

/// Records one GitHub API call. `operation` is one of the fixed diagnostic operation names;
/// `failure` names a transport or admission failure that produced no HTTP status.
// verus-boundary 400a0ad2c3c33c3f6b35d9ffeb8460c50e56e6294db6424273d7ab632821a887 Records the HTTP client histogram for a GitHub request with its method, status or failure class.
pub(crate) fn github(
    operation: &'static str,
    method: &axum::http::Method,
    status: Option<u16>,
    failure: Option<&'static str>,
    elapsed: Duration,
) {
    let mut attributes = vec![
        KeyValue::new("http.request.method", method_label(method)),
        KeyValue::new("server.address", "api.github.com"),
        KeyValue::new("lean4human.github.operation", operation),
    ];
    if let Some(status) = status {
        attributes.push(KeyValue::new(
            "http.response.status_code",
            i64::from(status),
        ));
        if status >= 400 {
            attributes.push(KeyValue::new("error.type", status.to_string()));
        }
    }
    if let Some(failure) = failure {
        attributes.push(KeyValue::new("error.type", failure));
    }
    instruments()
        .github_duration
        .record(elapsed.as_secs_f64(), &attributes);
}

/// Keeps the latest GitHub quota remaining per rate-limit resource for the gauge.
// verus-boundary 1583daf3d48bdf24f9bc5c4f18f6558a77d23e28e0f054883223f49a47410e44 Stores the reported remaining quota under a bounded resource name.
pub(crate) fn github_rate_limit(resource: Option<&str>, remaining: Option<u64>) {
    let (Some(resource), Some(remaining)) = (resource, remaining) else {
        return;
    };
    let resource = if !resource.is_empty()
        && resource.len() <= 32
        && resource
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'_')
    {
        resource
    } else {
        "_OTHER"
    };
    let remaining = i64::try_from(remaining).unwrap_or(i64::MAX);
    let mut values = GAUGES.rate_limit.lock().unwrap();
    if let Some(entry) = values.iter_mut().find(|(name, _)| name == resource) {
        entry.1 = remaining;
    } else if values.len() < 16 {
        values.push((resource.to_owned(), remaining));
    }
}

/// MongoDB command monitoring for `db.client.operation.duration`. Only the command name and the
/// collection name are read from a started command; documents, filters and replies are not.
#[derive(Default)]
struct MongoCommands {
    inflight: HashMap<i32, Arc<str>>,
    collections: Vec<Arc<str>>,
}

impl MongoCommands {
    // verus-boundary f02df2a8923359dc539bc4a0dca2d76761dd44e13df7e0e012b937144aa5fe91 Interns a collection name from the started command, capping distinct names and in-flight entries.
    fn start(&mut self, request_id: i32, collection: Option<&str>) {
        let Some(collection) = collection.filter(|name| {
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
        }) else {
            return;
        };
        let name = match self.collections.iter().find(|c| &***c == collection) {
            Some(name) => name.clone(),
            None if self.collections.len() < MAX_COLLECTIONS => {
                let name: Arc<str> = collection.into();
                self.collections.push(name.clone());
                name
            }
            None => "_OTHER".into(),
        };
        if self.inflight.len() >= MAX_INFLIGHT_COMMANDS {
            // Cancelled commands report no completion. Forget them rather than grow.
            self.inflight.clear();
        }
        self.inflight.insert(request_id, name);
    }
}

/// The collection a command targets: the string value of its first key, or `collection` for
/// `getMore`.
// verus-boundary 1f75987e33d34799a7048e4a4d4158a30743728b837da26b60020e6cede8b530 Reads the collection name field of a MongoDB command document.
fn command_collection<'a>(
    command_name: &str,
    command: &'a mongodb::bson::Document,
) -> Option<&'a str> {
    if command_name == "getMore" {
        return command.get_str("collection").ok();
    }
    command.iter().next().and_then(|(_, value)| value.as_str())
}

/// A MongoDB command event handler when OTLP metrics are enabled, otherwise none so the driver
/// keeps command monitoring off.
// verus-boundary a4d1f979361126bf08a6425bc841c80b8fb78351e05deae69d4d62fd409eec89 Builds the MongoDB driver command callback that records database client durations.
pub(crate) fn mongo_command_handler(
) -> Option<mongodb::event::EventHandler<mongodb::event::command::CommandEvent>> {
    use mongodb::event::command::CommandEvent;
    if !METRICS.load(Ordering::Relaxed) {
        return None;
    }
    let commands = Mutex::new(MongoCommands::default());
    Some(mongodb::event::EventHandler::callback(
        move |event: CommandEvent| {
            let (request_id, command_name, duration, error) = match event {
                CommandEvent::Started(started) => {
                    let collection = command_collection(&started.command_name, &started.command);
                    commands
                        .lock()
                        .unwrap()
                        .start(started.request_id, collection);
                    return;
                }
                CommandEvent::Succeeded(done) => {
                    (done.request_id, done.command_name, done.duration, None)
                }
                CommandEvent::Failed(failed) => (
                    failed.request_id,
                    failed.command_name,
                    failed.duration,
                    Some(mongo_error_type(&failed.failure)),
                ),
                _ => return,
            };
            let collection = commands.lock().unwrap().inflight.remove(&request_id);
            let mut attributes = vec![
                KeyValue::new("db.system.name", "mongodb"),
                KeyValue::new("db.operation.name", mongo_operation(&command_name)),
            ];
            if let Some(collection) = collection {
                attributes.push(KeyValue::new("db.collection.name", collection.to_string()));
            }
            if let Some(error) = error {
                attributes.push(KeyValue::new("error.type", error));
            }
            instruments()
                .db_duration
                .record(duration.as_secs_f64(), &attributes);
        },
    ))
}

// verus-boundary 324c3a3de451d3456ca05a920e30b02e227c6bebf30f0ace1b330c6c0ba8c20b Maps a MongoDB command name to a bounded set of operation names.
fn mongo_operation(name: &str) -> &'static str {
    const KNOWN: [&str; 20] = [
        "aggregate",
        "bulkWrite",
        "commitTransaction",
        "abortTransaction",
        "count",
        "createIndexes",
        "delete",
        "distinct",
        "endSessions",
        "find",
        "findAndModify",
        "getMore",
        "hello",
        "insert",
        "isMaster",
        "killCursors",
        "listCollections",
        "listIndexes",
        "ping",
        "update",
    ];
    KNOWN
        .iter()
        .find(|known| **known == name)
        .copied()
        .unwrap_or("_OTHER")
}

// verus-boundary 24e3af6041de9126d02d0ac6c8e30b51c6b96f2045186f12780c28f54741de12 Classifies a MongoDB driver error into a bounded error.type value.
fn mongo_error_type(error: &mongodb::error::Error) -> &'static str {
    use mongodb::error::ErrorKind;
    match error.kind.as_ref() {
        ErrorKind::Command(_) => "command",
        ErrorKind::Write(_) => "write",
        ErrorKind::Io(_) => "io",
        ErrorKind::ServerSelection { .. } => "server_selection",
        ErrorKind::Authentication { .. } => "authentication",
        _ => "_OTHER",
    }
}

/// Forwards span lifecycle to the trace layer but not events, so log fields never become span
/// events or attributes.
pub(crate) struct SpansOnly<L>(pub(crate) L);

impl<S, L> Layer<S> for SpansOnly<L>
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    L: Layer<S>,
{
    // verus-boundary 876150f75a595b5ac08281c725f7f08f6dab4d77151453be958623c090272369 Forwards layer registration to the wrapped trace layer.
    fn on_layer(&mut self, subscriber: &mut S) {
        self.0.on_layer(subscriber);
    }
    // verus-boundary b0d5e256af17a8f6fb4b508e0c4c697e9d9bc99b35d87bdc2a3887768895e0b3 Forwards span creation to the wrapped trace layer.
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        id: &tracing::span::Id,
        ctx: Context<'_, S>,
    ) {
        self.0.on_new_span(attrs, id, ctx);
    }
    // verus-boundary 573be67c4038847d6da735b987b03fc337fe419f6beb87c5ac5fc0fae5df3ae1 Forwards recorded span fields to the wrapped trace layer.
    fn on_record(
        &self,
        id: &tracing::span::Id,
        values: &tracing::span::Record<'_>,
        ctx: Context<'_, S>,
    ) {
        self.0.on_record(id, values, ctx);
    }
    // verus-boundary 312991d160baacae8ea16eab36e6065ba599f1110ac0bf64b63648f6a4aa8c9f Forwards span links to the wrapped trace layer.
    fn on_follows_from(
        &self,
        id: &tracing::span::Id,
        follows: &tracing::span::Id,
        ctx: Context<'_, S>,
    ) {
        self.0.on_follows_from(id, follows, ctx);
    }
    // verus-boundary c4374cf9c419aef141dc31a7c86e0a1f06c0899e994e06c3414e5c572975ac3a Forwards span entry to the wrapped trace layer.
    fn on_enter(&self, id: &tracing::span::Id, ctx: Context<'_, S>) {
        self.0.on_enter(id, ctx);
    }
    // verus-boundary 284c5bc986b48967bea3507112d0f0c93c3b8ef1d2427d449775694ca55d57a3 Forwards span exit to the wrapped trace layer.
    fn on_exit(&self, id: &tracing::span::Id, ctx: Context<'_, S>) {
        self.0.on_exit(id, ctx);
    }
    // verus-boundary ed6ab36dabe5e42fc9e1efdee14c2d53cda59bb72415babf5b44d8becd9320d3 Forwards span close to the wrapped trace layer.
    fn on_close(&self, id: tracing::span::Id, ctx: Context<'_, S>) {
        self.0.on_close(id, ctx);
    }
    // verus-boundary 2936b4e1b31b36d9059118b1e0b3e411396bc4d33246d48bbc4ed6eedb4a2622 Forwards span ID changes to the wrapped trace layer.
    fn on_id_change(&self, old: &tracing::span::Id, new: &tracing::span::Id, ctx: Context<'_, S>) {
        self.0.on_id_change(old, new, ctx);
    }
}

#[cfg(test)]
mod tests;
