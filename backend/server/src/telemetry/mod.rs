//! Log and trace output.
//!
//! Logs go to stdout and are filtered by `RUST_LOG`. A profiling trace can
//! also be written to a file that opens in <https://ui.perfetto.dev>.
//!
//! | Variable | Effect |
//! |---|---|
//! | `RUST_LOG` | Log filter. Defaults to `info`. |
//! | `LOREALM_LOG_FORMAT` | `pretty` (default) or `json`. |
//! | `LOREALM_LOG_SPANS` | `1` logs each span's duration when it closes. |
//! | `LOREALM_TRACE_FILE` | Writes a Chrome trace to this path. |
//! | `LOREALM_TRACE_FILTER` | Filter for the trace file. Defaults to `debug`. |
//!
//! Logs and traces must not identify users. Record IDs, counts, sizes and
//! durations. Never record names, message content, file paths or full URLs;
//! use [`redact`] when one of those has to appear.

pub mod redact;
mod stream;

use tower_http::{
    request_id::{MakeRequestId, RequestId},
    trace::{DefaultOnFailure, DefaultOnResponse, MakeSpan},
};
use tracing::{Level, Span};
use tracing_chrome::{ChromeLayerBuilder, FlushGuard, TraceStyle};
use tracing_subscriber::{
    EnvFilter, Layer, Registry, fmt, fmt::format::FmtSpan, layer::SubscriberExt,
    util::SubscriberInitExt,
};

pub use stream::InstrumentStream;

/// Header that carries a request's ID, both ways.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// Keeps the trace file open. Dropping it flushes the file.
#[must_use = "dropping the guard stops writing the trace file"]
pub struct TelemetryGuard {
    _chrome: Option<FlushGuard>,
}

/// Installs the global subscriber.
pub fn init() -> TelemetryGuard {
    let json = matches!(env("LOREALM_LOG_FORMAT").as_deref(), Some("json"));
    let span_events = match env("LOREALM_LOG_SPANS").as_deref() {
        Some("1" | "true") => FmtSpan::CLOSE,
        _ => FmtSpan::NONE,
    };

    let stdout: Box<dyn Layer<Registry> + Send + Sync> = if json {
        fmt::layer()
            .json()
            .with_current_span(true)
            .with_span_list(true)
            .with_span_events(span_events)
            .with_filter(filter(env("RUST_LOG"), "info"))
            .boxed()
    } else {
        fmt::layer()
            .with_span_events(span_events)
            .with_filter(filter(env("RUST_LOG"), "info"))
            .boxed()
    };

    let mut layers = vec![stdout];
    let mut guard = None;
    let mut trace_path = None;
    if let Some(path) = env("LOREALM_TRACE_FILE") {
        let (layer, flush) = ChromeLayerBuilder::new()
            .file(&path)
            .trace_style(TraceStyle::Async)
            .include_args(true)
            .build();
        layers.push(
            layer
                .with_filter(filter(env("LOREALM_TRACE_FILTER"), "debug"))
                .boxed(),
        );
        guard = Some(flush);
        trace_path = Some(redact::path(path.as_ref()).to_string());
    }

    tracing_subscriber::registry().with(layers).init();

    if let Some(path) = trace_path {
        tracing::info!(file = %path, "writing a profiling trace; it is complete once the server stops");
    }

    TelemetryGuard { _chrome: guard }
}

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// `directives`, or `default`, with noisy dependencies held at `warn`.
///
/// A dependency named in `directives` keeps the level given there.
fn filter(directives: Option<String>, default: &str) -> EnvFilter {
    let directives = directives.unwrap_or_else(|| default.to_owned());
    let mut filter = EnvFilter::new(&directives);
    for target in [
        "sqlx",
        "h2",
        "hyper_util",
        "reqwest",
        "wasmtime",
        "cranelift",
    ] {
        if !directives.contains(target) {
            filter =
                filter.add_directive(format!("{target}=warn").parse().expect("valid directive"));
        }
    }
    filter
}

/// Creates the `http` span every request runs in.
///
/// `user_id` is empty until the session middleware fills it in.
#[derive(Clone, Copy, Default)]
pub struct HttpSpan;

impl<B> MakeSpan<B> for HttpSpan {
    fn make_span(&mut self, request: &axum::http::Request<B>) -> Span {
        let request_id = request
            .headers()
            .get(REQUEST_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        tracing::info_span!(
            "http",
            method = %request.method(),
            // Path only: query strings can carry search text.
            path = request.uri().path(),
            request_id,
            user_id = tracing::field::Empty,
        )
    }
}

/// Logs each response at `debug`, with its status and latency.
pub fn on_response() -> DefaultOnResponse {
    DefaultOnResponse::new()
        .level(Level::DEBUG)
        .latency_unit(tower_http::LatencyUnit::Millis)
}

/// Logs each 5xx response, and each response body that fails mid-stream.
pub fn on_failure() -> DefaultOnFailure {
    DefaultOnFailure::new()
        .level(Level::ERROR)
        .latency_unit(tower_http::LatencyUnit::Millis)
}

/// Numbers requests from 1 upwards, unique for this server process.
#[derive(Clone, Default)]
pub struct CountingRequestId;

impl MakeRequestId for CountingRequestId {
    fn make_request_id<B>(&mut self, _: &axum::http::Request<B>) -> Option<RequestId> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Some(RequestId::new(id.to_string().parse().ok()?))
    }
}

/// Sets the `user_id` of the current request's span.
pub fn record_user(user_id: impl std::fmt::Display) {
    Span::current().record("user_id", tracing::field::display(user_id));
}

/// Makes `span` a root that follows from the current span.
///
/// Use it for background work spawned by a request. The work stays linked to
/// the request, but does not stretch the request's span in a trace.
pub fn detached(span: Span) -> Span {
    span.follows_from(Span::current());
    span
}

/// `tokio::task::spawn_blocking`, run inside the current span.
pub fn spawn_blocking<F, R>(f: F) -> tokio::task::JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let span = Span::current();
    tokio::task::spawn_blocking(move || span.in_scope(f))
}
