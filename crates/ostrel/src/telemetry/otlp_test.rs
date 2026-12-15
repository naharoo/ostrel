use std::time::Duration;

use ostrel_config::{OtlpConfig, OtlpProtocol};
use ostrel_core::spans::{FinishedSpan, SpanKind, SpanStatus};
use ostrel_core::trace_context::TraceId;
use ostrel_proto::identifiers::{NodeId, Ts};
use ostrel_testkit::collector::Collector;
use tokio::time::Instant;

use super::*;
use crate::telemetry::span_export::{ExportLimits, Flushed, SpanExport, node_resource};

fn config(endpoint: String, protocol: OtlpProtocol) -> OtlpConfig {
    OtlpConfig {
        endpoint,
        protocol,
        headers: None,
        sample_ratio: 1.0,
    }
}

fn sampled(name: &str) -> FinishedSpan {
    FinishedSpan {
        trace_id: TraceId::from_traceparent(
            "00-0af7651916cd43dd8448eb211c80319c-00f067aa0ba902b7-01",
        )
        .unwrap(),
        span_id: ostrel_backend::types::SpanId::try_from([0, 0, 0, 0, 0, 0, 0, 2]).unwrap(),
        parent_span_id: None,
        trace_flags: 1,
        trace_state: String::new(),
        name: name.to_owned(),
        kind: SpanKind::Internal,
        start: Ts::try_from(1_000_000).unwrap(),
        end: Ts::try_from(2_000_000).unwrap(),
        attributes: Vec::new(),
        events: Vec::new(),
        links: Vec::new(),
        status: SpanStatus::Unset,
    }
}

const BOUND: Duration = Duration::from_secs(30);

#[test]
fn headers_are_names_and_values_separated_by_commas_and_the_first_equals_sign() {
    assert_eq!(
        parse_headers("authorization=Bearer abc==, x-team = blue ,"),
        Ok(vec![
            ("authorization".to_owned(), "Bearer abc==".to_owned()),
            ("x-team".to_owned(), "blue".to_owned()),
        ])
    );
}

#[test]
fn a_header_entry_without_a_name_or_an_equals_sign_is_refused_without_showing_its_text() {
    for (text, entry) in [
        ("a=1,secret-without-equals", 2),
        ("=value", 1),
        ("a=1,,=x", 2),
    ] {
        let error = parse_headers(text).unwrap_err();
        assert_eq!(error, HeadersError::Malformed { entry }, "{text:?}");
        assert!(!error.to_string().contains("secret"), "{error}");
    }
}

#[test]
fn a_header_name_that_is_not_a_token_is_refused() {
    assert_eq!(
        parse_headers("a b=1"),
        Err(HeadersError::Malformed { entry: 1 })
    );
}

#[tokio::test]
async fn a_span_reaches_a_grpc_collector_with_the_headers_and_the_resource() {
    let collector = Collector::grpc().await.expect("a loopback port is free");
    let node_id = NodeId::generate();
    let exporter = span_exporter(
        &config(collector.endpoint(), OtlpProtocol::Grpc),
        Some("x-token=s3cret"),
    )
    .expect("the exporter is built");
    let export = SpanExport::start(exporter, &node_resource(node_id), ExportLimits::default());
    export.sink().finished(sampled("ostrel.call acme/Create"));
    let received = tokio::time::timeout(BOUND, collector.until_exports(1))
        .await
        .expect("the collector is sent the span");
    assert_eq!(export.flush(BOUND).await, Flushed::Done);
    assert_eq!(received.len(), 1);
    assert!(
        received[0]
            .headers
            .contains(&("x-token".to_owned(), "s3cret".to_owned())),
        "{:?}",
        received[0].headers
    );
    assert!(
        received[0]
            .resource
            .contains(&"service.name=ostrel".to_owned())
    );
    assert!(
        received[0]
            .resource
            .contains(&format!("service.instance.id={node_id}"))
    );
    assert_eq!(received[0].spans.len(), 1);
    assert_eq!(received[0].spans[0].name, "ostrel.call acme/Create");
    assert_eq!(
        received[0].spans[0].trace_id,
        vec![
            0x0a, 0xf7, 0x65, 0x19, 0x16, 0xcd, 0x43, 0xdd, 0x84, 0x48, 0xeb, 0x21, 0x1c, 0x80,
            0x31, 0x9c
        ]
    );
}

#[tokio::test]
async fn a_span_reaches_an_http_collector_on_the_traces_path_with_the_headers() {
    let collector = Collector::http().await.expect("a loopback port is free");
    let exporter = span_exporter(
        &config(format!("{}/", collector.endpoint()), OtlpProtocol::Http),
        Some("x-token=s3cret"),
    )
    .expect("the exporter is built");
    let export = SpanExport::start(
        exporter,
        &node_resource(NodeId::generate()),
        ExportLimits::default(),
    );
    export.sink().finished(sampled("ostrel.admit acme/Create"));
    let received = tokio::time::timeout(BOUND, collector.until_exports(1))
        .await
        .expect("the collector is sent the span");
    assert_eq!(export.flush(BOUND).await, Flushed::Done);
    assert_eq!(received[0].path, "/v1/traces");
    assert!(
        received[0]
            .headers
            .contains(&("x-token".to_owned(), "s3cret".to_owned())),
        "{:?}",
        received[0].headers
    );
    assert!(received[0].headers.contains(&(
        "content-type".to_owned(),
        "application/x-protobuf".to_owned()
    )));
    assert_eq!(received[0].spans[0].name, "ostrel.admit acme/Create");
}

#[tokio::test]
async fn an_endpoint_that_is_not_a_url_is_refused_when_the_exporter_is_built() {
    let error = span_exporter(&config("not a url".to_owned(), OtlpProtocol::Http), None)
        .map(|_exporter| ())
        .unwrap_err();
    assert!(matches!(error, OtlpSetupError::Build(_)), "{error}");
}

#[tokio::test(start_paused = true)]
async fn a_collector_that_never_answers_holds_the_flush_to_its_slice_only() {
    let collector = Collector::silent_grpc()
        .await
        .expect("a loopback port is free");
    let exporter = span_exporter(&config(collector.endpoint(), OtlpProtocol::Grpc), None)
        .expect("the exporter is built");
    let export = SpanExport::start(
        exporter,
        &node_resource(NodeId::generate()),
        ExportLimits::default(),
    );
    export.sink().finished(sampled("never answered"));
    let slice = Duration::from_secs(3);
    let started = Instant::now();
    assert_eq!(export.flush(slice).await, Flushed::TimedOut);
    assert_eq!(started.elapsed(), slice);
}
