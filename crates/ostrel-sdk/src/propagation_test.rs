use opentelemetry::trace::{
    SpanContext, SpanId, SpanKind, TraceContextExt, TraceFlags, TraceId, TraceState,
};
use opentelemetry::{Context, KeyValue, baggage::BaggageExt};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SpanData};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

use super::*;
use crate::call::Call;
use crate::outcome::{Completion, Failure, Interruption};
use crate::test_support::{attribute, recording};

const OP: &str = "acme.orders.v1.Orders/Create";
const TRACE: &str = "0af7651916cd43dd8448eb211c80319c";
const PARENT: &str = "b7ad6b7169203331";

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn op() -> OpId {
    OP.parse().unwrap()
}

fn remote_parent(flags: u8) -> SpanContext {
    SpanContext::new(
        TraceId::from_hex(TRACE).unwrap(),
        SpanId::from_hex(PARENT).unwrap(),
        TraceFlags::new(flags),
        true,
        TraceState::from_key_value([("vendor", "1")]).unwrap(),
    )
}

fn finished(exporter: &InMemorySpanExporter) -> Vec<SpanData> {
    exporter.get_finished_spans().unwrap()
}

fn current_in(context: &Context) -> context::ContextGuard {
    context.clone().attach()
}

use opentelemetry::context;

#[test]
fn with_no_provider_and_no_current_context_nothing_is_injected() {
    let span = CallSpan::begin(&op());
    assert_eq!(span.trace(), None);
    assert_eq!(
        Call::of(op(), vec![]).traced(span.trace()).header().trace,
        None
    );
}

#[test]
fn with_no_provider_the_context_the_application_has_is_passed_on_as_it_is() {
    let parent = Context::new().with_remote_span_context(remote_parent(1));
    let _current = current_in(&parent);
    let sent = CallSpan::begin(&op())
        .trace()
        .expect("a context is injected");
    assert_eq!(sent.traceparent, format!("00-{TRACE}-{PARENT}-01"));
    assert_eq!(sent.tracestate, "vendor=1");
}

#[test]
fn a_call_is_a_client_span_under_the_current_span_and_its_own_context_is_injected() {
    let exporter = recording();
    let parent = Context::new().with_remote_span_context(remote_parent(1));
    let _current = current_in(&parent);

    let span = CallSpan::begin(&op());
    let sent = span.trace().expect("a context is injected");
    drop(span);

    let spans = finished(&exporter);
    assert_eq!(spans.len(), 1);
    let span = &spans[0];
    assert_eq!(span.name, format!("ostrel.call {OP}"));
    assert_eq!(span.span_kind, SpanKind::Client);
    assert_eq!(span.parent_span_id, SpanId::from_hex(PARENT).unwrap());
    assert_eq!(
        span.span_context.trace_id(),
        TraceId::from_hex(TRACE).unwrap()
    );
    assert_eq!(
        sent.traceparent,
        format!("00-{TRACE}-{}-01", span.span_context.span_id())
    );
    assert_eq!(sent.tracestate, "vendor=1");
}

#[test]
fn a_call_with_no_current_span_starts_a_trace_of_its_own() {
    let exporter = recording();
    let span = CallSpan::begin(&op());
    let sent = span.trace().expect("a context is injected");
    drop(span);
    let spans = finished(&exporter);
    assert_eq!(spans[0].parent_span_id, SpanId::INVALID);
    assert_eq!(
        sent.traceparent,
        format!(
            "00-{}-{}-01",
            spans[0].span_context.trace_id(),
            spans[0].span_context.span_id()
        )
    );
}

#[test]
fn the_baggage_of_the_current_context_is_injected_percent_encoded() {
    let _exporter = recording();
    let parent = Context::new()
        .with_remote_span_context(remote_parent(1))
        .with_baggage([
            KeyValue::new("user", "ana maria"),
            KeyValue::new("tier", "a,b=c"),
        ]);
    let _current = current_in(&parent);
    let sent = CallSpan::begin(&op()).trace().unwrap();
    let mut pairs: Vec<&str> = sent.baggage.split(',').collect();
    pairs.sort_unstable();
    assert_eq!(pairs, vec!["tier=a%2Cb%3Dc", "user=ana%20maria"]);
}

#[test]
fn a_call_that_goes_out_carries_the_injected_context_in_its_header() {
    let _exporter = recording();
    let span = CallSpan::begin(&op());
    let sent = span.trace();
    assert!(sent.is_some());
    assert_eq!(
        Call::of(op(), vec![]).traced(sent.clone()).header().trace,
        sent
    );
}

fn invocation_trace() -> TraceContext {
    TraceContext {
        traceparent: format!("00-{TRACE}-{PARENT}-01"),
        tracestate: "vendor=1".to_owned(),
        baggage: "user=ana%20maria,tier=gold".to_owned(),
    }
}

#[test]
fn a_handler_runs_in_a_consumer_span_that_is_a_child_of_the_attempt_span_with_the_baggage_restored()
{
    let exporter = recording();
    let handling = handling(&op(), call_id(), Some(&invocation_trace()));
    let seen = {
        let _current = handling.clone().attach();
        let current = Context::current();
        let mut baggage: Vec<(String, String)> = current
            .baggage()
            .iter()
            .map(|(key, (value, _metadata))| (key.to_string(), value.to_string()))
            .collect();
        baggage.sort();
        (current.span().span_context().span_id(), baggage)
    };
    drop(handling);

    let spans = finished(&exporter);
    assert_eq!(spans.len(), 1);
    let span = &spans[0];
    assert_eq!(span.name, format!("ostrel.handle {OP}"));
    assert_eq!(span.span_kind, SpanKind::Consumer);
    assert_eq!(span.parent_span_id, SpanId::from_hex(PARENT).unwrap());
    assert_eq!(
        span.span_context.trace_id(),
        TraceId::from_hex(TRACE).unwrap()
    );
    assert_eq!(seen.0, span.span_context.span_id());
    assert_eq!(
        seen.1,
        vec![
            ("tier".to_owned(), "gold".to_owned()),
            ("user".to_owned(), "ana maria".to_owned())
        ]
    );
}

#[test]
fn an_invocation_with_no_usable_context_gets_a_handler_span_of_a_trace_of_its_own() {
    let exporter = recording();
    for trace in [
        None,
        Some(TraceContext {
            traceparent: "not-a-traceparent".to_owned(),
            ..TraceContext::default()
        }),
    ] {
        drop(handling(&op(), call_id(), trace.as_ref()));
    }
    let spans = finished(&exporter);
    assert_eq!(spans.len(), 2);
    assert!(
        spans
            .iter()
            .all(|span| span.parent_span_id == SpanId::INVALID)
    );
}

#[test]
fn with_no_provider_a_handler_still_sees_the_callers_context() {
    let handling = handling(&op(), call_id(), Some(&invocation_trace()));
    let _current = handling.attach();
    let current = Context::current();
    assert_eq!(
        current.span().span_context().trace_id(),
        TraceId::from_hex(TRACE).unwrap()
    );
    assert_eq!(
        current.span().span_context().span_id(),
        SpanId::from_hex(PARENT).unwrap(),
        "no provider, no span of its own: the caller's span is the current one"
    );
    assert_eq!(
        current.baggage().get("tier").map(ToString::to_string),
        Some("gold".to_owned())
    );
}

fn status_of(spans: &[SpanData]) -> Status {
    spans[0].status.clone()
}

#[test]
fn a_call_span_names_the_system_the_op_and_once_accepted_the_call() {
    let exporter = recording();
    let span = CallSpan::begin(&op());
    span.accepted(call_id());
    drop(span);
    let spans = finished(&exporter);
    assert_eq!(
        attribute(&spans[0], "rpc.system").as_deref(),
        Some("ostrel")
    );
    assert_eq!(attribute(&spans[0], "ostrel.op").as_deref(), Some(OP));
    assert_eq!(
        attribute(&spans[0], "ostrel.call_id").as_deref(),
        Some(CALL)
    );
}

#[test]
fn a_call_span_that_was_never_accepted_names_no_call() {
    let exporter = recording();
    drop(CallSpan::begin(&op()));
    assert_eq!(attribute(&finished(&exporter)[0], "ostrel.call_id"), None);
}

#[test]
fn a_call_span_is_unset_when_the_call_was_answered() {
    let exporter = recording();
    let span = CallSpan::begin(&op());
    span.completed(&Completion::Response(b"ok".to_vec()));
    drop(span);
    assert_eq!(status_of(&finished(&exporter)), Status::Unset);
}

#[test]
fn a_call_span_is_an_error_naming_the_code_and_never_the_detail_when_the_call_failed() {
    let exporter = recording();
    let span = CallSpan::begin(&op());
    span.completed(&Completion::Failed(Failure::interrupted(
        Interruption::InvalidRequest {
            detail: "secret detail".to_owned(),
        },
    )));
    drop(span);
    let status = status_of(&finished(&exporter));
    assert!(
        matches!(&status, Status::Error { description } if description.starts_with("the call failed with ") && !description.contains("secret")),
        "{status:?}"
    );
}

#[test]
fn a_handler_span_names_the_system_the_op_and_the_call() {
    let exporter = recording();
    drop(handling(&op(), call_id(), None));
    let spans = finished(&exporter);
    assert_eq!(
        attribute(&spans[0], "rpc.system").as_deref(),
        Some("ostrel")
    );
    assert_eq!(attribute(&spans[0], "ostrel.op").as_deref(), Some(OP));
    assert_eq!(
        attribute(&spans[0], "ostrel.call_id").as_deref(),
        Some(CALL)
    );
}

fn sent_by_a_handler_that_received(header: &str) -> String {
    let trace = TraceContext {
        baggage: header.to_owned(),
        ..TraceContext::default()
    };
    let handling = handling(&op(), call_id(), Some(&trace));
    let _current = handling.attach();
    CallSpan::begin(&op())
        .trace()
        .map_or_else(String::new, |sent| sent.baggage)
}

#[test]
fn baggage_a_handler_did_not_change_is_sent_on_exactly_as_it_came() {
    let _exporter = recording();
    let header = "user=ana%2fmaria;prop=1;other,tier=gold ;p";
    assert_eq!(sent_by_a_handler_that_received(header), header);
}

#[test]
fn baggage_a_handler_changed_is_sent_with_every_members_properties() {
    let _exporter = recording();
    let trace = TraceContext {
        baggage: "user=ana;prop=1".to_owned(),
        ..TraceContext::default()
    };
    let handling = handling(&op(), call_id(), Some(&trace));
    let changed = handling.with_baggage([
        opentelemetry::baggage::KeyValueMetadata::new("user", "ana", "prop=1"),
        opentelemetry::baggage::KeyValueMetadata::new("tier", "a b", "q=2"),
    ]);
    let _current = changed.attach();
    let sent = CallSpan::begin(&op()).trace().unwrap().baggage;
    let mut members: Vec<&str> = sent.split(',').collect();
    members.sort_unstable();
    assert_eq!(members, vec!["tier=a%20b;q=2", "user=ana;prop=1"]);
}

#[test]
fn a_baggage_key_is_sent_as_it_is_and_one_that_is_not_a_token_is_not_sent() {
    let _exporter = recording();
    let parent = Context::new().with_baggage([
        KeyValue::new("my.key-1", "v"),
        KeyValue::new("bad key", "v"),
        KeyValue::new("", "v"),
    ]);
    let _current = current_in(&parent);
    assert_eq!(
        CallSpan::begin(&op()).trace().unwrap().baggage,
        "my.key-1=v"
    );
}

#[test]
fn a_received_baggage_keeps_the_properties_of_its_members_and_drops_what_is_not_a_member() {
    let _exporter = recording();
    let trace = TraceContext {
        baggage: "a=1;x=y,not a member,b%20c=2,d=%zz,e=5".to_owned(),
        ..TraceContext::default()
    };
    let handling = handling(&op(), call_id(), Some(&trace));
    let baggage = handling.baggage();
    assert_eq!(
        baggage.len(),
        3,
        "a, e and b%20c, whose key is never decoded"
    );
    assert_eq!(
        baggage.get("b%20c").map(ToString::to_string),
        Some("2".to_owned())
    );
    assert_eq!(baggage.get_with_metadata("a").unwrap().1.as_str(), "x=y");
    assert_eq!(
        baggage.get("e").map(ToString::to_string),
        Some("5".to_owned())
    );
}

#[test]
fn a_traceparent_that_is_not_exactly_one_the_node_writes_starts_the_handler_span_as_a_root() {
    let exporter = recording();
    let bad_ones = [
        format!("01-{TRACE}-{PARENT}-01"),
        format!("00-{TRACE}-{PARENT}-01-extra"),
        format!("00-{}-{PARENT}-01", TRACE.to_uppercase()),
        "00-1-1-1".to_owned(),
        format!("00-+af7651916cd43dd8448eb211c80319c-{PARENT}-01"),
        format!("00-{TRACE}-{PARENT}-1"),
        format!("00-{TRACE}-{PARENT}"),
        format!("00-{}-{PARENT}-01", "0".repeat(32)),
        format!("00-{TRACE}-{}-01", "0".repeat(16)),
        String::new(),
    ];
    for bad in &bad_ones {
        let trace = TraceContext {
            traceparent: bad.clone(),
            ..TraceContext::default()
        };
        drop(handling(&op(), call_id(), Some(&trace)));
        let spans = finished(&exporter);
        assert_eq!(
            spans.last().unwrap().parent_span_id,
            SpanId::INVALID,
            "{bad:?}"
        );
    }
    assert_eq!(finished(&exporter).len(), bad_ones.len());
}

#[test]
fn a_traceparent_that_is_not_one_is_said_at_debug_with_the_call_and_not_shown() {
    let _exporter = recording();
    let (logs, _logger) = crate::responder::test_support::captured();
    let trace = TraceContext {
        traceparent: "secret-garbage".to_owned(),
        ..TraceContext::default()
    };
    drop(handling(&op(), call_id(), Some(&trace)));
    let logged = logs.text();
    assert!(logged.contains(CALL), "{logged}");
    assert!(!logged.contains("secret-garbage"), "{logged}");
}

#[tokio::test]
async fn the_handler_future_is_built_inside_the_handler_span_and_the_span_is_unset_when_it_answers()
{
    let exporter = recording();
    let context = handling(&op(), call_id(), None);
    let built_in = std::cell::Cell::new(None);
    let output = in_handling(
        context,
        || {
            built_in.set(Some(Context::current().span().span_context().span_id()));
            async { 7 }
        },
        |_output: &i32| None,
    )
    .await;
    assert_eq!(output, 7);
    let spans = finished(&exporter);
    assert_eq!(built_in.get(), Some(spans[0].span_context.span_id()));
    assert_eq!(status_of(&spans), Status::Unset);
}

#[tokio::test]
async fn a_handler_that_fails_has_an_error_span_with_the_reason_it_gave() {
    let exporter = recording();
    let output = in_handling(
        handling(&op(), call_id(), None),
        || async { 7 },
        |_output: &i32| Some("it failed"),
    )
    .await;
    assert_eq!(output, 7);
    assert_eq!(status_of(&finished(&exporter)), Status::error("it failed"));
}

#[tokio::test]
async fn a_handler_that_is_dropped_before_it_finishes_has_an_error_span() {
    let exporter = recording();
    let running = in_handling(
        handling(&op(), call_id(), None),
        std::future::pending::<i32>,
        |_output: &i32| None,
    );
    let _timed_out = tokio::time::timeout(std::time::Duration::from_millis(10), running).await;
    assert_eq!(
        status_of(&finished(&exporter)),
        Status::error("the handler did not finish")
    );
}

#[test]
fn a_call_span_is_an_error_when_the_op_answered_with_a_declared_error() {
    let exporter = recording();
    let ostrel_gateway_proto::ostrel::gateway::v1::invoke_server_frame::Frame::Final(frame) =
        crate::test_support::declared("acme.orders.v1.OutOfStock")
    else {
        panic!("a declared error is a final frame");
    };
    let span = CallSpan::begin(&op());
    span.completed(&Completion::of_final(frame));
    drop(span);
    assert_eq!(
        status_of(&finished(&exporter)),
        Status::error("the op answered with a declared error")
    );
}

#[test]
fn the_current_trace_is_the_current_span_and_baggage_and_none_without_either() {
    let _exporter = recording();
    assert_eq!(current_trace(), None);

    let parent = Context::new()
        .with_remote_span_context(remote_parent(1))
        .with_baggage([KeyValue::new("user", "ana")]);
    let _current = current_in(&parent);
    let sent = current_trace().expect("a context is injected");

    assert_eq!(sent.traceparent, format!("00-{TRACE}-{PARENT}-01"));
    assert_eq!(sent.tracestate, "vendor=1");
    assert_eq!(sent.baggage, "user=ana");
}
