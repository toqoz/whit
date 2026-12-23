//! Diagnostics for Whit operations, native task scopes and HTTP attempts.
#![forbid(unsafe_code)]
pub mod http;
#[cfg(feature = "inspect")]
pub mod inspect;
pub mod native;

use tracing::{
    Event, Level, Metadata, Subscriber,
    span::{Attributes, Id, Record},
    subscriber::SetGlobalDefaultError,
};
use tracing_subscriber::{
    Layer,
    filter::Targets,
    fmt::{MakeWriter, format::FmtSpan},
    layer::{Context, Identity, SubscriberExt},
    registry::LookupSpan,
};

/// Install local diagnostics once at application startup. Never replaces an
/// existing subscriber. Enable the tracing feature on the components in use.
pub fn init() -> Result<(), SetGlobalDefaultError> {
    tracing::subscriber::set_global_default(subscriber(std::io::stderr))
}

/// Emit completed spans, including their active ancestry and busy/idle times.
/// A writer runs synchronously. It must not block or call back into Whit.
/// Apps with an existing subscriber can consume the same spans directly.
pub fn subscriber<W>(writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    local(writer, false)
}

/// Include individual SQLite calls and available row counts at DEBUG.
/// This never enables SQL text, parameter or payload capture.
pub fn detailed_subscriber<W>(writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    local(writer, true)
}

fn local<W>(writer: W, detailed: bool) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    local_with(writer, detailed, Targets::new())
}

fn local_with<W>(writer: W, detailed: bool, extra: Targets) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::registry()
        .with(formatter(writer))
        .with(local_targets(detailed).with_targets(extra))
}

fn local_targets(detailed: bool) -> Targets {
    targets(detailed).with_target("whit_inspect", Level::INFO)
}

fn formatter<S, W>(writer: W) -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_span_events(FmtSpan::CLOSE)
        .with_target(true)
}

/// Attach this filter to a custom subscriber layer such as OpenTelemetry.
/// Local preview identifiers are intentionally excluded from this filter.
pub fn targets(detailed: bool) -> Targets {
    let level = if detailed { Level::DEBUG } else { Level::INFO };
    Targets::new()
        .with_target("whit_query", level)
        .with_target("whit_sync", level)
        .with_target("whit_sqlite", level)
        .with_target("whit_native", Level::INFO)
        .with_target("whit_http", Level::INFO)
}

/// Forward only the static names of explicitly selected (target, name) events.
/// Never format fields, messages or parent spans, even on a matching event.
/// The callback runs synchronously. Use [native::LogQueue] to reach a sink.
pub fn event_names(
    allow: &'static [(&'static str, &'static str)],
    report: impl Fn(&'static str) + Send + Sync + 'static,
) -> impl Subscriber + Send + Sync {
    tracing_subscriber::registry().with(Diagnostics {
        allow,
        report,
        targets: Targets::new(),
        traces: Identity::new(),
    })
}

/// Keep the same diagnostics as [event_names] and send ordinary detailed
/// Whit traces to a separate writer. Selected events never reach the
/// formatter, even inside a span. For local development only.
///
/// Use [native::LogQueue::into_writer] to share one queue with the hook.
pub fn event_names_with_traces<W>(
    allow: &'static [(&'static str, &'static str)],
    report: impl Fn(&'static str) + Send + Sync + 'static,
    writer: W,
) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::registry().with(Diagnostics {
        allow,
        report,
        targets: local_targets(true),
        traces: formatter(writer),
    })
}

struct Diagnostics<F, L> {
    allow: &'static [(&'static str, &'static str)],
    report: F,
    targets: Targets,
    traces: L,
}

impl<F, L> Diagnostics<F, L> {
    fn selected(&self, meta: &Metadata<'_>) -> bool {
        meta.is_event() && self.allow.contains(&(meta.target(), meta.name()))
    }

    fn detailed(&self, meta: &Metadata<'_>) -> bool {
        self.targets.would_enable(meta.target(), meta.level())
    }
}

impl<S: Subscriber, F: Fn(&'static str) + 'static, L: Layer<S>> Layer<S> for Diagnostics<F, L> {
    fn enabled(&self, meta: &Metadata<'_>, _: Context<'_, S>) -> bool {
        self.selected(meta) || self.detailed(meta)
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        // Direct dispatch can skip enabled(). Nested events during field
        // evaluation can also replace a per-layer filter's thread-local state.
        // Route once, using the event actually being delivered.
        let meta = event.metadata();
        if self.selected(meta) {
            (self.report)(meta.name());
        } else if self.detailed(meta) {
            self.traces.on_event(event, ctx);
        }
    }

    // Only the trace formatter needs span state for ancestry and close timing.
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        self.traces.on_new_span(attrs, id, ctx);
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        self.traces.on_record(id, values, ctx);
    }

    fn on_enter(&self, id: &Id, ctx: Context<'_, S>) {
        self.traces.on_enter(id, ctx);
    }

    fn on_exit(&self, id: &Id, ctx: Context<'_, S>) {
        self.traces.on_exit(id, ctx);
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        self.traces.on_close(id, ctx);
    }
}
