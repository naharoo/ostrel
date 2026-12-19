//! The spans a node finishes, converted to OpenTelemetry's span data and handed to an exporter through a bounded
//! queue.
//!
//! The sink never blocks and never fails the call a span describes: a span the queue cannot take is dropped and
//! counted, and an exporter that does not answer is given up on after a bound. Only spans whose trace flags say
//! sampled are queued.

use std::borrow::Cow;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use opentelemetry::trace::{
    Event, Link, SpanContext, SpanId as OtelSpanId, SpanKind as OtelKind, Status, TraceFlags,
    TraceId as OtelTraceId, TraceState,
};
use opentelemetry::{Array, InstrumentationScope, Key, KeyValue, StringValue, Value};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::trace::{SpanData, SpanEvents, SpanExporter, SpanLinks};
use ostrel_backend::types::SpanId;
use ostrel_core::spans::{
    FinishedSpan, SpanAttribute, SpanEvent, SpanEventKind, SpanKind, SpanLink, SpanSink,
    SpanStatus, UserValue,
};
use ostrel_core::trace_context::{SAMPLED, TraceId};
use ostrel_gateway_proto::identifiers::{NodeId, Ts};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};

use crate::version;

/// How long the warning about dropped or refused spans waits before it speaks again.
const WARNING_INTERVAL: Duration = Duration::from_secs(60);

/// The bounds of the queue and of what leaves it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ExportLimits {
    /// Spans the queue holds; one that finds it full is dropped.
    pub(crate) queue: usize,
    /// Spans in one export.
    pub(crate) batch: usize,
    /// How long the exporter waits for more spans once it has one.
    pub(crate) schedule_delay: Duration,
    /// How long one export may take before it is given up.
    pub(crate) export_timeout: Duration,
}

impl Default for ExportLimits {
    fn default() -> Self {
        Self {
            queue: 2048,
            batch: 512,
            schedule_delay: Duration::from_secs(1),
            export_timeout: Duration::from_secs(10),
        }
    }
}

/// The resource every span of this node is exported with.
pub(crate) fn node_resource(node_id: NodeId) -> Resource {
    Resource::builder_empty()
        .with_attributes([
            KeyValue::new("service.name", "ostrel"),
            KeyValue::new("service.instance.id", node_id.to_string()),
            KeyValue::new("service.version", version::BINARY_VERSION),
        ])
        .build()
}

/// `span` as OpenTelemetry's span data.
pub(crate) fn span_data(span: &FinishedSpan) -> SpanData {
    let mut events = SpanEvents::default();
    events.events = span.events.iter().map(event).collect();
    let mut links = SpanLinks::default();
    links.links = span.links.iter().map(link).collect();
    let trace_state = TraceState::from_str(&span.trace_state).unwrap_or_default();
    SpanData {
        span_context: SpanContext::new(
            trace_id(span.trace_id),
            span_id(span.span_id),
            TraceFlags::new(span.trace_flags),
            false,
            trace_state,
        ),
        parent_span_id: span.parent_span_id.map_or(OtelSpanId::INVALID, span_id),
        parent_span_is_remote: span.kind == SpanKind::Server && span.parent_span_id.is_some(),
        span_kind: kind(span.kind),
        name: Cow::Owned(span.name.clone()),
        start_time: system_time(span.start),
        end_time: system_time(span.end),
        attributes: span.attributes.iter().flat_map(attribute).collect(),
        dropped_attributes_count: 0,
        events,
        links,
        status: match span.status {
            SpanStatus::Unset => Status::Unset,
            SpanStatus::Error => Status::error(""),
        },
        instrumentation_scope: InstrumentationScope::builder("ostrel")
            .with_version(version::BINARY_VERSION)
            .build(),
    }
}

fn trace_id(id: TraceId) -> OtelTraceId {
    OtelTraceId::from_bytes(*id.as_bytes())
}

fn span_id(id: SpanId) -> OtelSpanId {
    OtelSpanId::from_bytes(*id.as_bytes())
}

fn kind(kind: SpanKind) -> OtelKind {
    match kind {
        SpanKind::Server => OtelKind::Server,
        SpanKind::Internal => OtelKind::Internal,
        SpanKind::Producer => OtelKind::Producer,
    }
}

fn system_time(at: Ts) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_micros(at.unix_micros().unsigned_abs())
}

fn attribute(attribute: &SpanAttribute) -> Vec<KeyValue> {
    let named = single_attribute(attribute);
    if let SpanAttribute::Op(op) = attribute {
        return vec![
            KeyValue::new("rpc.service", op.service().to_owned()),
            KeyValue::new("rpc.method", op.method().to_owned()),
            named,
        ];
    }
    vec![named]
}

fn single_attribute(attribute: &SpanAttribute) -> KeyValue {
    match attribute {
        SpanAttribute::Op(op) => KeyValue::new("ostrel.op", op.to_string()),
        SpanAttribute::RpcSystem => KeyValue::new("rpc.system", "ostrel"),
        SpanAttribute::CallId(call_id) => KeyValue::new("ostrel.call_id", call_id.to_string()),
        SpanAttribute::Attempt(attempt) => KeyValue::new("ostrel.attempt", i64::from(*attempt)),
        SpanAttribute::Group(group) => KeyValue::new("ostrel.group", group.to_string()),
        SpanAttribute::ExchangePattern(pattern) => {
            KeyValue::new("ostrel.exchange_pattern", pattern.as_str_name())
        }
        SpanAttribute::Outcome(outcome) => KeyValue::new("ostrel.outcome", outcome.as_str_name()),
        SpanAttribute::Executed(executed) => {
            KeyValue::new("ostrel.executed", executed.as_str_name())
        }
        SpanAttribute::ClientId(client) => {
            KeyValue::new("ostrel.client_id", client.as_str().to_owned())
        }
        SpanAttribute::Tenant(tenant) => KeyValue::new("ostrel.tenant", tenant.as_str().to_owned()),
        SpanAttribute::User(user) => KeyValue::new(
            Key::new(format!("ostrel.user.{}", user.name())),
            match user.value() {
                UserValue::Text(text) => Value::from(text.clone()),
                UserValue::Texts(texts) => Value::Array(Array::String(
                    texts.iter().cloned().map(StringValue::from).collect(),
                )),
                UserValue::Bool(flag) => Value::Bool(*flag),
                UserValue::Int(number) => Value::I64(*number),
            },
        ),
    }
}

fn event(event: &SpanEvent) -> Event {
    let (name, attributes) = match &event.kind {
        SpanEventKind::CancelRequested { reason } => (
            "cancel_requested",
            vec![KeyValue::new("reason", reason.clone())],
        ),
        SpanEventKind::DeadlineReached => ("deadline_reached", Vec::new()),
        SpanEventKind::RetryScheduled { delay } => (
            "retry_scheduled",
            vec![KeyValue::new("delay", delay.as_secs_f64())],
        ),
        SpanEventKind::Redelivered => ("redelivered", Vec::new()),
    };
    Event::new(name, system_time(event.at), attributes, 0)
}

fn link(link: &SpanLink) -> Link {
    Link::new(
        SpanContext::new(
            trace_id(link.trace_id),
            span_id(link.span_id),
            TraceFlags::SAMPLED,
            true,
            TraceState::default(),
        ),
        Vec::new(),
        0,
    )
}

/// Speaks at most once in [`WARNING_INTERVAL`], on tokio's clock, which the export task's own timers run on.
#[derive(Debug, Default)]
struct Throttle(Mutex<Option<Instant>>);

impl Throttle {
    fn due(&self) -> bool {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if last.is_some_and(|last| now.duration_since(last) < WARNING_INTERVAL) {
            return false;
        }
        *last = Some(now);
        true
    }
}

/// What the sink and the export task both count.
#[derive(Debug, Default)]
struct Counts {
    /// Every sampled span the queue refused, since the node started.
    dropped: AtomicU64,
    /// The drops no line has reported yet.
    unreported: AtomicU64,
    /// The sampled spans that were queued and not yet exported: the queue and the batch in flight.
    unexported: AtomicU64,
}

impl Counts {
    fn drop_one(&self) {
        let _total = self.dropped.fetch_add(1, Ordering::Relaxed);
        let _pending = self.unreported.fetch_add(1, Ordering::Relaxed);
    }

    /// Says how many spans were dropped since the last line, if any were.
    fn report_drops(&self) {
        let dropped = self.unreported.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            tracing::warn!(
                dropped,
                total = self.dropped.load(Ordering::Relaxed),
                "spans were dropped because the export queue is full or closed, or too many ends were being described"
            );
        }
    }
}

/// The sink of a node that exports: it queues the sampled spans and drops what does not fit.
struct QueuedSpans {
    queue: mpsc::Sender<SpanData>,
    counts: Arc<Counts>,
    /// Set once a flush begins, after which a closed queue is expected.
    flushing: AtomicBool,
    stopped_said: AtomicBool,
}

impl SpanSink for QueuedSpans {
    fn finished(&self, span: FinishedSpan) {
        if span.trace_flags & SAMPLED == 0 {
            return;
        }
        match self.queue.try_reserve() {
            Ok(permit) => {
                let _queued = self.counts.unexported.fetch_add(1, Ordering::Relaxed);
                permit.send(span_data(&span));
            }
            Err(TrySendError::Full(())) => self.counts.drop_one(),
            Err(TrySendError::Closed(())) => {
                self.counts.drop_one();
                if !self.flushing.load(Ordering::Relaxed) {
                    self.say_stopped();
                }
            }
        }
    }

    fn lost(&self) {
        self.counts.drop_one();
    }
}

impl QueuedSpans {
    fn say_stopped(&self) {
        if !self.stopped_said.swap(true, Ordering::Relaxed) {
            tracing::error!(
                "the export task of this node stopped, so its spans are not exported any more"
            );
        }
    }
}

/// Whether the spans left in the queue were exported within the slice a flush was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flushed {
    Done,
    TimedOut,
    /// The export task had ended before the flush: it panicked.
    Stopped,
}

/// The exporter of a node: the sink the node's spans go to, and the task that sends them.
pub struct SpanExport {
    sink: Arc<QueuedSpans>,
    stop: Arc<Notify>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl SpanExport {
    /// Starts sending to `exporter`, which describes the node by `resource`.
    pub(crate) fn start<E: SpanExporter + 'static>(
        mut exporter: E,
        resource: &Resource,
        limits: ExportLimits,
    ) -> Self {
        exporter.set_resource(resource);
        let (queue, spans) = mpsc::channel(limits.queue.max(1));
        let counts = Arc::new(Counts::default());
        let sink = Arc::new(QueuedSpans {
            queue,
            counts: Arc::clone(&counts),
            flushing: AtomicBool::new(false),
            stopped_said: AtomicBool::new(false),
        });
        let stop = Arc::new(Notify::new());
        let worker = tokio::spawn(send(exporter, spans, Arc::clone(&stop), counts, limits));
        Self {
            sink,
            stop,
            worker: Mutex::new(Some(worker)),
        }
    }

    pub fn sink(&self) -> Arc<dyn SpanSink> {
        Arc::<QueuedSpans>::clone(&self.sink)
    }

    /// How many sampled spans the queue refused.
    #[cfg(test)]
    pub fn dropped(&self) -> u64 {
        self.sink.counts.dropped.load(Ordering::Relaxed)
    }

    /// How many sampled spans were queued and are not yet exported, the batch being exported included.
    pub fn unexported(&self) -> u64 {
        self.sink.counts.unexported.load(Ordering::Relaxed)
    }

    /// Stops taking spans and exports those queued, for at most `slice`. A span that ends later is dropped.
    pub async fn flush(&self, slice: Duration) -> Flushed {
        self.sink.flushing.store(true, Ordering::Relaxed);
        self.stop.notify_one();
        let Some(worker) = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return Flushed::Done;
        };
        let abort = worker.abort_handle();
        let flushed = match tokio::time::timeout(slice, worker).await {
            Ok(Ok(())) => Flushed::Done,
            Ok(Err(_panicked)) => {
                self.sink.say_stopped();
                Flushed::Stopped
            }
            Err(_elapsed) => {
                abort.abort();
                Flushed::TimedOut
            }
        };
        self.sink.counts.report_drops();
        flushed
    }
}

async fn send<E: SpanExporter>(
    exporter: E,
    mut spans: mpsc::Receiver<SpanData>,
    stop: Arc<Notify>,
    counts: Arc<Counts>,
    limits: ExportLimits,
) {
    let refused = Throttle::default();
    let mut report = tokio::time::interval_at(Instant::now() + WARNING_INTERVAL, WARNING_INTERVAL);
    report.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut batch = Vec::with_capacity(limits.batch);
    let mut stopping = false;
    loop {
        if !stopping {
            tokio::select! {
                biased;
                () = stop.notified() => {
                    stopping = true;
                    spans.close();
                }
                _received = spans.recv_many(&mut batch, limits.batch) => {}
                _ticked = report.tick() => counts.report_drops(),
            }
        }
        if stopping {
            let _taken = spans.recv_many(&mut batch, limits.batch).await;
        } else if !batch.is_empty() && batch.len() < limits.batch {
            tokio::select! {
                biased;
                () = stop.notified() => {
                    stopping = true;
                    spans.close();
                }
                () = tokio::time::sleep(limits.schedule_delay) => {}
            }
            while batch.len() < limits.batch {
                let Ok(more) = spans.try_recv() else { break };
                batch.push(more);
            }
        }
        if batch.is_empty() {
            if stopping || spans.is_closed() {
                return;
            }
            continue;
        }
        let in_batch = batch.len() as u64;
        let sent = tokio::time::timeout(
            limits.export_timeout,
            exporter.export(std::mem::take(&mut batch)),
        )
        .await;
        let _batch = counts.unexported.fetch_sub(in_batch, Ordering::Relaxed);
        match sent {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                if refused.due() {
                    tracing::warn!(%error, "the collector refused a batch of spans");
                }
            }
            Err(_elapsed) => {
                if refused.due() {
                    tracing::warn!("the collector did not answer a batch of spans in time");
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "span_export_test.rs"]
mod span_export_test;
