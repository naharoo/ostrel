use opentelemetry::trace::{
    SpanContext, SpanId, SpanKind, TraceContextExt, TraceFlags, TraceId, TraceState,
};
use opentelemetry::{Context, KeyValue, baggage::BaggageExt, global};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use ostrel_proto::identifiers::OpId;
use ostrel_proto::ostrel::gateway::v1::TraceContext;

use super::*;
use crate::call::Call;

const OP: &str = "acme.orders.v1.Orders/Create";
const TRACE: &str = "0af7651916cd43dd8448eb211c80319c";
const PARENT: &str = "b7ad6b7169203331";

fn op() -> OpId {
    OP.parse().unwrap()
}

/// Installs a provider whose spans a test reads. The provider is process-wide, so each test of this module
/// runs in a process of its own, as every test of the workspace does.
fn recording() -> InMemorySpanExporter {
    let exporter = InMemorySpanExporter::default();
    global::set_tracer_provider(
        SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build(),
    );
    exporter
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
    let handling = handling(&op(), Some(&invocation_trace()));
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
        drop(handling(&op(), trace.as_ref()));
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
    let handling = handling(&op(), Some(&invocation_trace()));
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
