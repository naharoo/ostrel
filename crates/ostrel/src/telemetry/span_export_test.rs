use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use opentelemetry::trace::{SpanKind as OtelKind, Status};
use opentelemetry::{Array, Key, KeyValue, StringValue, Value};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::{OTelSdkError, OTelSdkResult};
use opentelemetry_sdk::trace::{SpanData, SpanExporter};
use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_backend::types::SpanId;
use ostrel_core::spans::{
    ClientName, FinishedSpan, SpanAttribute, SpanEvent, SpanEventKind, SpanKind, SpanLink,
    SpanStatus, TenantName,
};
use ostrel_core::trace_context::TraceId;

use crate::version;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Executed, OutcomeCode};
use ostrel_values::{NodeId, Ts};
use tokio::sync::{Notify, Semaphore};
use tokio::time::Instant;

use super::*;

const TRACE: &str = "0af7651916cd43dd8448eb211c80319c";
const OP: &str = "acme.orders.v1.Orders/Create";

fn trace_id() -> TraceId {
    TraceId::from_traceparent(&format!("00-{TRACE}-00f067aa0ba902b7-01")).unwrap()
}

fn span_id(last: u8) -> SpanId {
    SpanId::try_from([0, 0, 0, 0, 0, 0, 0, last]).unwrap()
}

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn finished(name: &str, flags: u8) -> FinishedSpan {
    FinishedSpan {
        trace_id: trace_id(),
        span_id: span_id(2),
        parent_span_id: Some(span_id(1)),
        trace_flags: flags,
        trace_state: String::new(),
        name: name.to_owned(),
        kind: SpanKind::Internal,
        start: ts(1_000_000),
        end: ts(3_500_000),
        attributes: Vec::new(),
        events: Vec::new(),
        links: Vec::new(),
        status: SpanStatus::Unset,
    }
}

fn at(micros: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_micros(micros)
}

fn attribute_of(data: &SpanData, key: &str) -> Option<Value> {
    data.attributes
        .iter()
        .find(|pair| pair.key.as_str() == key)
        .map(|pair| pair.value.clone())
}

#[test]
fn a_span_keeps_its_ids_its_parent_its_name_and_its_times() {
    let mut span = finished("ostrel.call acme.orders.v1.Orders/Create", 0x01);
    span.trace_state = "vendor=opaque".to_owned();
    let data = span_data(&span);
    assert_eq!(
        data.span_context.trace_id().to_bytes(),
        *span.trace_id.as_bytes()
    );
    assert_eq!(
        data.span_context.span_id().to_bytes(),
        *span.span_id.as_bytes()
    );
    assert_eq!(
        data.parent_span_id.to_bytes(),
        *span_id(1).as_bytes(),
        "the parent"
    );
    assert_eq!(data.span_context.trace_flags().to_u8(), 0x01);
    assert_eq!(data.span_context.trace_state().header(), "vendor=opaque");
    assert_eq!(data.name, "ostrel.call acme.orders.v1.Orders/Create");
    assert_eq!(data.start_time, at(1_000_000));
    assert_eq!(data.end_time, at(3_500_000));
}

#[test]
fn the_root_of_a_trace_has_no_parent() {
    let mut span = finished("ostrel.admit", 0x01);
    span.parent_span_id = None;
    assert_eq!(
        span_data(&span).parent_span_id,
        opentelemetry::trace::SpanId::INVALID
    );
}

#[test]
fn a_tracestate_that_is_not_one_is_dropped_and_the_span_is_still_exported() {
    let mut span = finished("ostrel.admit", 0x01);
    span.trace_state = "not a tracestate".to_owned();
    assert_eq!(span_data(&span).span_context.trace_state().header(), "");
}

#[test]
fn the_kinds_are_the_ones_the_spec_names() {
    for (kind, expected) in [
        (SpanKind::Server, OtelKind::Server),
        (SpanKind::Internal, OtelKind::Internal),
        (SpanKind::Producer, OtelKind::Producer),
    ] {
        let mut span = finished("ostrel.call", 0x01);
        span.kind = kind;
        assert_eq!(span_data(&span).span_kind, expected, "{kind:?}");
    }
}

#[test]
fn an_error_span_is_an_error_and_any_other_is_unset() {
    let mut span = finished("ostrel.call", 0x01);
    assert_eq!(span_data(&span).status, Status::Unset);
    span.status = SpanStatus::Error;
    assert_eq!(span_data(&span).status, Status::error(""));
}

#[test]
fn every_attribute_is_named_and_typed_as_the_spec_lists_it() {
    let call_id = CallId::generate();
    let mut span = finished("ostrel.attempt", 0x01);
    span.attributes = vec![
        SpanAttribute::RpcSystem,
        SpanAttribute::Op(OP.parse().unwrap()),
        SpanAttribute::CallId(call_id),
        SpanAttribute::Attempt(3),
        SpanAttribute::Group("eu".parse().unwrap()),
        SpanAttribute::ExchangePattern(ExchangePattern::RequestResponse),
        SpanAttribute::Outcome(OutcomeCode::DeadlineExceeded),
        SpanAttribute::Executed(Executed::Unknown),
        SpanAttribute::ClientId(ClientName::new("billing")),
        SpanAttribute::Tenant(TenantName::new("acme")),
    ];
    let data = span_data(&span);
    let text = |key: &str| attribute_of(&data, key);
    assert_eq!(text("rpc.system"), Some(Value::from("ostrel")));
    let op: ostrel_gateway_proto::identifiers::OpId = OP.parse().unwrap();
    assert_eq!(
        text("rpc.service"),
        Some(Value::from(op.service().to_owned()))
    );
    assert_eq!(
        text("rpc.method"),
        Some(Value::from(op.method().to_owned()))
    );
    assert_eq!(text("ostrel.op"), Some(Value::from(OP)));
    assert_eq!(
        text("ostrel.call_id"),
        Some(Value::from(call_id.to_string()))
    );
    assert_eq!(text("ostrel.attempt"), Some(Value::I64(3)));
    assert_eq!(text("ostrel.group"), Some(Value::from("eu")));
    assert_eq!(
        text("ostrel.exchange_pattern"),
        Some(Value::from(ExchangePattern::RequestResponse.as_str_name()))
    );
    assert_eq!(
        text("ostrel.outcome"),
        Some(Value::from(OutcomeCode::DeadlineExceeded.as_str_name()))
    );
    assert_eq!(
        text("ostrel.executed"),
        Some(Value::from(Executed::Unknown.as_str_name()))
    );
    assert_eq!(text("ostrel.client_id"), Some(Value::from("billing")));
    assert_eq!(text("ostrel.tenant"), Some(Value::from("acme")));
    assert_eq!(data.attributes.len(), 12, "no attribute is added");
}

#[test]
fn a_users_attribute_is_named_after_the_user_and_keeps_its_type() {
    let mut span = finished("ostrel.admit", 0x01);
    let listed: Vec<String> = ["team", "roles", "staff", "level"]
        .map(str::to_owned)
        .into();
    let mut attributes = Attributes::default();
    for (name, value) in [
        ("team", AttributeValue::String("blue".to_owned())),
        (
            "roles",
            AttributeValue::StringList(vec!["a".to_owned(), "b".to_owned()]),
        ),
        ("staff", AttributeValue::Bool(true)),
        ("level", AttributeValue::Int(-4)),
    ] {
        attributes.insert(name.to_owned(), value);
    }
    span.attributes = listed
        .iter()
        .filter_map(|name| SpanAttribute::user(name, &attributes, &listed))
        .collect();
    let data = span_data(&span);
    assert_eq!(
        attribute_of(&data, "ostrel.user.team"),
        Some(Value::from("blue"))
    );
    assert_eq!(
        attribute_of(&data, "ostrel.user.roles"),
        Some(Value::Array(Array::String(vec![
            StringValue::from("a"),
            StringValue::from("b")
        ])))
    );
    assert_eq!(
        attribute_of(&data, "ostrel.user.staff"),
        Some(Value::Bool(true))
    );
    assert_eq!(
        attribute_of(&data, "ostrel.user.level"),
        Some(Value::I64(-4))
    );
}

#[test]
fn the_four_events_are_named_dated_and_carry_what_the_spec_says() {
    let mut span = finished("ostrel.call", 0x01);
    span.events = vec![
        SpanEvent {
            at: ts(1_100_000),
            kind: SpanEventKind::CancelRequested {
                reason: "operator".to_owned(),
            },
        },
        SpanEvent {
            at: ts(1_200_000),
            kind: SpanEventKind::DeadlineReached,
        },
        SpanEvent {
            at: ts(1_300_000),
            kind: SpanEventKind::RetryScheduled {
                delay: Duration::from_millis(1_500),
            },
        },
        SpanEvent {
            at: ts(1_400_000),
            kind: SpanEventKind::Redelivered,
        },
    ];
    let data = span_data(&span);
    let seen: Vec<(String, SystemTime, Vec<KeyValue>)> = data
        .events
        .iter()
        .map(|event| {
            (
                event.name.to_string(),
                event.timestamp,
                event.attributes.clone(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            (
                "cancel_requested".to_owned(),
                at(1_100_000),
                vec![KeyValue::new("reason", "operator")]
            ),
            ("deadline_reached".to_owned(), at(1_200_000), vec![]),
            (
                "retry_scheduled".to_owned(),
                at(1_300_000),
                vec![KeyValue::new("delay", 1.5_f64)]
            ),
            ("redelivered".to_owned(), at(1_400_000), vec![]),
        ]
    );
}

#[test]
fn a_link_names_the_trace_and_the_span_it_points_at() {
    let other =
        TraceId::from_traceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
            .unwrap();
    let mut span = finished("ostrel.admit", 0x01);
    span.links = vec![SpanLink {
        trace_id: other,
        span_id: span_id(9),
    }];
    let data = span_data(&span);
    assert_eq!(data.links.len(), 1);
    let link = &data.links[0];
    assert_eq!(link.span_context.trace_id().to_bytes(), *other.as_bytes());
    assert_eq!(
        link.span_context.span_id().to_bytes(),
        *span_id(9).as_bytes()
    );
    assert!(link.span_context.is_remote());
}

#[test]
fn the_scope_is_ostrel_at_the_version_of_the_binary() {
    let data = span_data(&finished("ostrel.call", 0x01));
    assert_eq!(data.instrumentation_scope.name(), "ostrel");
    assert_eq!(
        data.instrumentation_scope.version(),
        Some(version::BINARY_VERSION)
    );
}

#[test]
fn the_resource_names_the_service_the_node_and_the_version() {
    let node_id = NodeId::generate();
    let resource = node_resource(node_id);
    let value = |key: &str| resource.get(&Key::new(key.to_owned()));
    assert_eq!(value("service.name"), Some(Value::from("ostrel")));
    assert_eq!(
        value("service.instance.id"),
        Some(Value::from(node_id.to_string()))
    );
    assert_eq!(
        value("service.version"),
        Some(Value::from(version::BINARY_VERSION))
    );
    assert_eq!(resource.len(), 3);
}

/// An exporter a test holds: it records every batch it is handed, and a call can be held open until the test
/// lets it go, made to fail, or made never to answer.
#[derive(Debug, Clone, Default)]
struct Scripted {
    batches: Arc<Mutex<Vec<Vec<String>>>>,
    resource: Arc<Mutex<Option<Resource>>>,
    attempts: Arc<AtomicUsize>,
    entered: Arc<Notify>,
    release: Option<Arc<Semaphore>>,
    hangs_first: bool,
    fails_first: bool,
    panics: bool,
}

impl Scripted {
    fn held() -> Self {
        Self {
            release: Some(Arc::new(Semaphore::new(0))),
            ..Self::default()
        }
    }

    fn batches(&self) -> Vec<Vec<String>> {
        self.batches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl SpanExporter for Scripted {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        self.entered.notify_one();
        assert!(!self.panics, "the exporter panics");
        if self.hangs_first && attempt == 0 {
            std::future::pending::<()>().await;
        }
        if let Some(release) = &self.release {
            release
                .acquire()
                .await
                .expect("the test never closes the gate")
                .forget();
        }
        if self.fails_first && attempt == 0 {
            return Err(OTelSdkError::InternalFailure("refused".to_owned()));
        }
        self.batches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(batch.iter().map(|span| span.name.to_string()).collect());
        Ok(())
    }

    fn set_resource(&mut self, resource: &Resource) {
        *self.resource.lock().unwrap_or_else(PoisonError::into_inner) = Some(resource.clone());
    }
}

fn limits(queue: usize) -> ExportLimits {
    ExportLimits {
        queue,
        batch: 512,
        schedule_delay: Duration::ZERO,
        export_timeout: Duration::from_secs(10),
    }
}

const SLICE: Duration = Duration::from_secs(60);

#[tokio::test(start_paused = true)]
async fn a_sampled_span_reaches_the_exporter_and_an_unsampled_one_does_not() {
    let exporter = Scripted::default();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    let sink = export.sink();
    sink.finished(finished("sampled", 0x01));
    sink.finished(finished("unsampled", 0x00));
    sink.finished(finished("other flags, sampled", 0x03));
    sink.finished(finished("other flags, not sampled", 0x02));
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    assert_eq!(
        exporter.batches().concat(),
        vec!["sampled".to_owned(), "other flags, sampled".to_owned()]
    );
    assert_eq!(export.dropped(), 0, "an unsampled span is not a drop");
}

#[tokio::test(start_paused = true)]
async fn the_exporter_is_given_the_resource_before_any_span() {
    let exporter = Scripted::default();
    let resource = Resource::builder_empty()
        .with_attribute(KeyValue::new("service.name", "ostrel"))
        .build();
    let export = SpanExport::start(exporter.clone(), &resource, limits(8));
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    let given = exporter.resource.lock().unwrap().clone();
    assert_eq!(given, Some(resource));
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_the_span_counts_it_and_never_blocks_the_sink() {
    let exporter = Scripted::held();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(2),
    );
    let sink = export.sink();
    sink.finished(finished("first", 0x01));
    exporter.entered.notified().await;
    sink.finished(finished("second", 0x01));
    sink.finished(finished("third", 0x01));
    assert_eq!(export.dropped(), 0, "the queue holds two");
    sink.finished(finished("fourth", 0x01));
    sink.finished(finished("fifth", 0x01));
    assert_eq!(export.dropped(), 2);
    exporter.release.as_ref().unwrap().add_permits(8);
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    assert_eq!(
        exporter.batches(),
        vec![
            vec!["first".to_owned()],
            vec!["second".to_owned(), "third".to_owned()]
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn spans_are_exported_in_batches_no_larger_than_the_limit() {
    let exporter = Scripted::default();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        ExportLimits {
            batch: 2,
            ..limits(8)
        },
    );
    let sink = export.sink();
    for name in ["a", "b", "c", "d", "e"] {
        sink.finished(finished(name, 0x01));
    }
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    let sizes: Vec<usize> = exporter.batches().iter().map(Vec::len).collect();
    assert_eq!(exporter.batches().concat(), ["a", "b", "c", "d", "e"]);
    assert!(sizes.iter().all(|size| *size <= 2), "{sizes:?}");
}

#[tokio::test(start_paused = true)]
async fn an_export_that_never_answers_is_given_up_after_its_bound_and_the_next_batch_goes_out() {
    let exporter = Scripted {
        hangs_first: true,
        ..Scripted::default()
    };
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    let sink = export.sink();
    let started = Instant::now();
    sink.finished(finished("lost", 0x01));
    exporter.entered.notified().await;
    sink.finished(finished("kept", 0x01));
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
    assert_eq!(exporter.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(exporter.batches(), vec![vec!["kept".to_owned()]]);
}

#[tokio::test(start_paused = true)]
async fn an_export_that_fails_does_not_stop_the_next_one() {
    let exporter = Scripted {
        fails_first: true,
        ..Scripted::default()
    };
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    let sink = export.sink();
    sink.finished(finished("refused", 0x01));
    exporter.entered.notified().await;
    sink.finished(finished("accepted", 0x01));
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    assert_eq!(exporter.batches(), vec![vec!["accepted".to_owned()]]);
}

#[tokio::test(start_paused = true)]
async fn a_flush_gives_up_at_its_slice_when_the_collector_never_answers() {
    let exporter = Scripted::held();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    let sink = export.sink();
    sink.finished(finished("pending", 0x01));
    exporter.entered.notified().await;
    let slice = Duration::from_secs(3);
    let started = Instant::now();
    assert_eq!(export.flush(slice).await, Flushed::TimedOut);
    assert_eq!(started.elapsed(), slice);
}

#[tokio::test(start_paused = true)]
async fn a_span_that_ends_after_the_flush_is_dropped_and_counted() {
    let (logs, _logger) = crate::test_support::logging();
    let exporter = Scripted::default();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    let sink = export.sink();
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    sink.finished(finished("late", 0x01));
    assert_eq!(export.dropped(), 1);
    assert_eq!(
        lines_with(&logs, "the export task of this node stopped"),
        Vec::<String>::new(),
        "a queue closed by the flush is not a dead export task"
    );
    assert_eq!(exporter.batches(), Vec::<Vec<String>>::new());
}

/// A burst of `count` drops at a time when the queue holds two and the exporter is held, which a test then lets
/// go so that the export task is idle.
async fn dropping(export: &SpanExport, exporter: &Scripted, count: usize) {
    let sink = export.sink();
    sink.finished(finished("in flight", 0x01));
    exporter.entered.notified().await;
    sink.finished(finished("queued one", 0x01));
    sink.finished(finished("queued two", 0x01));
    for _ in 0..count {
        sink.finished(finished("dropped", 0x01));
    }
    exporter.release.as_ref().unwrap().add_permits(8);
}

fn lines_with(logs: &crate::test_support::Logs, text: &str) -> Vec<String> {
    logs.text()
        .lines()
        .filter(|line| line.contains(text))
        .map(str::to_owned)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_burst_of_drops_and_then_silence_is_reported_in_one_line_with_the_whole_count_and_the_total()
 {
    let (logs, _logger) = crate::test_support::logging();
    let exporter = Scripted::held();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(2),
    );

    dropping(&export, &exporter, 4).await;
    tokio::time::sleep(WARNING_INTERVAL + Duration::from_secs(1)).await;

    let lines = lines_with(&logs, "spans were dropped");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("dropped=4"), "{}", lines[0]);
    assert!(lines[0].contains("total=4"), "{}", lines[0]);
    assert_eq!(export.dropped(), 4);
}

#[tokio::test(start_paused = true)]
async fn each_line_carries_the_drops_since_the_last_one_and_the_total_and_a_quiet_interval_says_nothing()
 {
    let (logs, _logger) = crate::test_support::logging();
    let exporter = Scripted::held();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(2),
    );
    let after_an_interval = WARNING_INTERVAL + Duration::from_secs(1);

    dropping(&export, &exporter, 3).await;
    tokio::time::sleep(after_an_interval).await;
    let sink = export.sink();
    sink.lost();
    sink.lost();
    tokio::time::sleep(after_an_interval).await;
    tokio::time::sleep(after_an_interval).await;

    let lines = lines_with(&logs, "spans were dropped");
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].contains("dropped=3") && lines[0].contains("total=3"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("dropped=2") && lines[1].contains("total=5"),
        "{}",
        lines[1]
    );
}

#[tokio::test(start_paused = true)]
async fn the_drops_a_flush_leaves_unreported_are_reported_by_it() {
    let (logs, _logger) = crate::test_support::logging();
    let exporter = Scripted::held();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(2),
    );

    dropping(&export, &exporter, 2).await;
    assert_eq!(export.flush(SLICE).await, Flushed::Done);

    let lines = lines_with(&logs, "spans were dropped");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("dropped=2") && lines[0].contains("total=2"),
        "{}",
        lines[0]
    );
}

#[tokio::test(start_paused = true)]
async fn a_collector_that_refuses_or_does_not_answer_is_said_in_one_line_each() {
    let (logs, _logger) = crate::test_support::logging();
    let refusing = Scripted {
        fails_first: true,
        ..Scripted::default()
    };
    let export = SpanExport::start(
        refusing.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    export.sink().finished(finished("refused", 0x01));
    refusing.entered.notified().await;
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    let lines = lines_with(&logs, "the collector refused a batch of spans");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("refused"), "{}", lines[0]);

    let hanging = Scripted {
        hangs_first: true,
        ..Scripted::default()
    };
    let export = SpanExport::start(
        hanging.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    export.sink().finished(finished("unanswered", 0x01));
    hanging.entered.notified().await;
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    assert_eq!(
        lines_with(
            &logs,
            "the collector did not answer a batch of spans in time"
        )
        .len(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn an_export_task_that_died_is_its_own_flush_outcome_and_is_said_once_as_an_error() {
    let (logs, _logger) = crate::test_support::logging();
    let exporter = Scripted {
        panics: true,
        ..Scripted::default()
    };
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(8),
    );
    let sink = export.sink();
    sink.finished(finished("kills the task", 0x01));
    exporter.entered.notified().await;
    sink.finished(finished("after the death", 0x01));
    sink.finished(finished("and another", 0x01));
    assert_eq!(
        lines_with(&logs, "the export task of this node stopped").len(),
        1,
        "the sink says so when it finds the queue closed with no flush begun"
    );

    assert_eq!(export.flush(SLICE).await, Flushed::Stopped);

    let lines = lines_with(&logs, "the export task of this node stopped");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("ERROR"), "{}", lines[0]);
    assert_eq!(export.dropped(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_spans_not_yet_exported_are_the_queued_and_the_batch_in_flight() {
    let exporter = Scripted::held();
    let export = SpanExport::start(
        exporter.clone(),
        &Resource::builder_empty().build(),
        limits(4),
    );
    let sink = export.sink();
    assert_eq!(export.unexported(), 0);
    sink.finished(finished("in flight", 0x01));
    exporter.entered.notified().await;
    sink.finished(finished("queued", 0x01));
    sink.finished(finished("also queued", 0x01));
    assert_eq!(export.unexported(), 3);

    exporter.release.as_ref().unwrap().add_permits(8);
    assert_eq!(export.flush(SLICE).await, Flushed::Done);
    assert_eq!(export.unexported(), 0);
}

#[test]
fn the_parent_of_an_admission_is_the_callers_span_and_so_is_marked_remote() {
    let mut span = finished("ostrel.admit acme/Create", 0x01);
    span.kind = SpanKind::Server;
    span.parent_span_id = Some(span_id(1));
    assert!(span_data(&span).parent_span_is_remote);
}

#[test]
fn the_root_of_a_trace_the_node_started_has_no_remote_parent_and_a_local_child_has_a_local_one() {
    let mut root = finished("ostrel.admit acme/Create", 0x01);
    root.kind = SpanKind::Server;
    root.parent_span_id = None;
    assert!(!span_data(&root).parent_span_is_remote);

    for kind in [SpanKind::Internal, SpanKind::Producer] {
        let mut child = finished("ostrel.attempt acme/Create", 0x01);
        child.kind = kind;
        child.parent_span_id = Some(span_id(1));
        assert!(!span_data(&child).parent_span_is_remote, "{kind:?}");
    }
}
