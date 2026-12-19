use std::time::Duration;

use ostrel_config::{OtlpConfig, OtlpProtocol};
use ostrel_core::spans::{FinishedSpan, SpanKind, SpanStatus};
use ostrel_core::trace_context::TraceId;
use ostrel_gateway_proto::identifiers::{NodeId, Ts};
use ostrel_testkit::collector::Collector;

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

fn pairs(headers: Result<HeaderMap, HeadersError>) -> Result<Vec<(String, String)>, HeadersError> {
    headers.map(|headers| {
        let mut pairs: Vec<(String, String)> = headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    value.to_str().unwrap_or("not text").to_owned(),
                )
            })
            .collect();
        pairs.sort();
        pairs
    })
}

#[test]
fn headers_are_names_and_values_separated_by_commas_and_the_first_equals_sign() {
    assert_eq!(
        pairs(parse_headers("authorization=Bearer abc==, x-team = blue ,")),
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

#[test]
fn a_header_value_is_percent_decoded_as_the_environment_variable_format_has_it() {
    assert_eq!(
        pairs(parse_headers(
            "authorization=Bearer%20abc%3D%3D,x-team=a%2Cb"
        )),
        Ok(vec![
            ("authorization".to_owned(), "Bearer abc==".to_owned()),
            ("x-team".to_owned(), "a,b".to_owned()),
        ])
    );
}

#[test]
fn a_header_value_is_never_shown_by_the_debug_text_of_the_headers() {
    let headers = parse_headers("x-token=s3cret").unwrap();
    assert!(!format!("{headers:?}").contains("s3cret"), "{headers:?}");
}

#[test]
fn the_grpc_interceptor_replaces_every_metadata_entry_with_those_of_the_config() {
    let mut config = MetadataMap::new();
    let _previous = config.insert("x-token", "s3cret".parse().unwrap());
    let mut interceptor = ConfigMetadata(config);
    let mut request = GrpcRequest::new(());
    let _previous = request
        .metadata_mut()
        .insert("x-token", "from-the-environment".parse().unwrap());
    let _previous = request
        .metadata_mut()
        .insert("x-extra", "from-the-environment".parse().unwrap());

    let request = interceptor.call(request).unwrap();

    let metadata: Vec<_> = request
        .metadata()
        .clone()
        .into_headers()
        .into_iter()
        .collect();
    assert_eq!(metadata.len(), 1, "{metadata:?}");
    assert_eq!(request.metadata().get("x-token").unwrap(), "s3cret");
}

#[test]
fn an_http_request_keeps_its_content_type_and_gets_the_config_headers_and_the_user_agent_only() {
    let client =
        ExportClient::new(parse_headers("x-token=s3cret,user-agent=custom").unwrap()).unwrap();
    let request = Request::post("http://collector/v1/traces")
        .header("content-type", "application/x-protobuf")
        .header("x-token", "from-the-environment")
        .header("x-extra", "from-the-environment")
        .header("user-agent", "OTel-OTLP-Exporter-Rust/0")
        .body(Bytes::from_static(b"body"))
        .unwrap();

    let sent = client.restricted(request).unwrap();

    let mut names: Vec<_> = sent.headers().keys().map(HeaderName::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, vec!["content-type", "user-agent", "x-token"]);
    assert_eq!(sent.headers()["x-token"], "s3cret");
    assert_eq!(sent.headers()["user-agent"], "custom");
    assert_eq!(sent.headers()["content-type"], "application/x-protobuf");
    assert_eq!(sent.body(), &Bytes::from_static(b"body"));
}

#[test]
fn a_compressed_http_export_is_refused_because_no_compression_is_configured() {
    let client = ExportClient::new(HeaderMap::new()).unwrap();
    let request = Request::post("http://collector/v1/traces")
        .header("content-encoding", "gzip")
        .body(Bytes::new())
        .unwrap();

    let error = client.restricted(request).unwrap_err();

    assert_eq!(
        error.to_string(),
        "the export is compressed, and no compression is configured"
    );
}

#[test]
fn a_header_value_that_cannot_be_sent_is_refused_by_the_number_of_its_entry_without_showing_it() {
    for text in [
        "a=1,b=caf\u{e9}",
        "a=1,b=x\u{7}y",
        "a=1,b=%07",
        "a=1,b=%C3%A9",
        "a=1,b=%zz",
        "a=1,b=%4",
    ] {
        let error = parse_headers(text).unwrap_err();
        assert_eq!(error, HeadersError::Malformed { entry: 2 }, "{text:?}");
        assert_eq!(error.to_string(), "entry 2 is not a usable name=value");
    }
}

#[tokio::test]
async fn both_protocols_refuse_the_same_header_before_an_exporter_is_built() {
    for protocol in [OtlpProtocol::Grpc, OtlpProtocol::Http] {
        let error = span_exporter(
            &config("http://127.0.0.1:4317".to_owned(), protocol),
            Some("a=1,b=caf\u{e9}"),
        )
        .map(|_exporter| ())
        .unwrap_err();
        assert!(
            matches!(
                error,
                OtlpSetupError::Headers(HeadersError::Malformed { entry: 2 })
            ),
            "{protocol:?}: {error}"
        );
    }
}

#[tokio::test]
async fn an_http_export_that_is_answered_with_a_redirect_is_not_followed() {
    let second = Collector::http().await.expect("a loopback port is free");
    let first = Collector::http_redirecting_to(&second.endpoint())
        .await
        .expect("a loopback port is free");
    let exporter = span_exporter(
        &config(first.endpoint(), OtlpProtocol::Http),
        Some("x-token=s3cret"),
    )
    .expect("the exporter is built");
    let export = SpanExport::start(
        exporter,
        &node_resource(NodeId::generate()),
        ExportLimits::default(),
    );
    export.sink().finished(sampled("redirected"));
    let sent = tokio::time::timeout(BOUND, first.until_exports(1))
        .await
        .expect("the first collector is sent the span");
    assert_eq!(sent.len(), 1);
    assert_eq!(export.flush(BOUND).await, Flushed::Done);
    assert_eq!(second.received(), vec![]);
}

#[tokio::test]
async fn an_http_export_carries_the_headers_of_the_config_and_the_nodes_own_user_agent_only() {
    let collector = Collector::http().await.expect("a loopback port is free");
    let exporter = span_exporter(
        &config(collector.endpoint(), OtlpProtocol::Http),
        Some("x-token=s3cret"),
    )
    .expect("the exporter is built");
    let export = SpanExport::start(
        exporter,
        &node_resource(NodeId::generate()),
        ExportLimits::default(),
    );
    export.sink().finished(sampled("headers"));
    let received = tokio::time::timeout(BOUND, collector.until_exports(1))
        .await
        .expect("the collector is sent the span");
    assert_eq!(export.flush(BOUND).await, Flushed::Done);
    let mut names: Vec<&str> = received[0]
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "accept",
            "content-length",
            "content-type",
            "host",
            "user-agent",
            "x-token"
        ]
    );
    assert!(received[0].headers.contains(&(
        "user-agent".to_owned(),
        format!("ostrel/{}", version::BINARY_VERSION)
    )));
}

#[tokio::test]
async fn an_endpoint_that_is_not_a_url_is_refused_when_the_exporter_is_built() {
    let error = span_exporter(&config("not a url".to_owned(), OtlpProtocol::Http), None)
        .map(|_exporter| ())
        .unwrap_err();
    assert!(matches!(error, OtlpSetupError::Build(_)), "{error}");
}

#[tokio::test]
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
    tokio::time::timeout(BOUND, collector.until_arrivals(1))
        .await
        .expect("the export reached the collector");

    assert_eq!(
        export.flush(Duration::from_millis(100)).await,
        Flushed::TimedOut
    );
}
