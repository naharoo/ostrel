use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{SpanData, SpanExporter};
use ostrel_backend::types::{CallMove, CallState, LedTo, Made, Moved};
use ostrel_config::{ObservabilityConfig, OtlpConfig, OtlpProtocol, SecretRef, SecretSource};
use ostrel_core::spans::{FinishedSpan, SampleRatio, SpanDetail, SpanKind, SpanStatus};
use ostrel_core::trace_context::TraceId;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome};
use ostrel_testkit::collector::Collector;
use ostrel_values::{NodeId, Ts};
use tokio::time::Instant;

use super::*;
use crate::telemetry::span_export::Flushed;

fn secrets_of<'a>(
    env: &'a dyn Fn(&str) -> Option<OsString>,
    files: &'a dyn Fn(&Path) -> std::io::Result<Vec<u8>>,
) -> SecretSource<'a> {
    SecretSource {
        env_var: env,
        read_file: files,
    }
}

fn no_file(_path: &Path) -> std::io::Result<Vec<u8>> {
    Err(std::io::ErrorKind::NotFound.into())
}

fn configured(endpoint: String, ratio: f64, headers: Option<SecretRef>) -> ObservabilityConfig {
    ObservabilityConfig {
        otlp: Some(OtlpConfig {
            endpoint,
            protocol: OtlpProtocol::Grpc,
            headers,
            sample_ratio: ratio,
        }),
        ..ObservabilityConfig::default()
    }
}

fn sampled() -> FinishedSpan {
    FinishedSpan {
        trace_id: TraceId::from_traceparent(
            "00-0af7651916cd43dd8448eb211c80319c-00f067aa0ba902b7-01",
        )
        .unwrap(),
        span_id: ostrel_backend::types::SpanId::try_from([0, 0, 0, 0, 0, 0, 0, 2]).unwrap(),
        parent_span_id: None,
        trace_flags: 1,
        trace_state: String::new(),
        name: "ostrel.call".to_owned(),
        kind: SpanKind::Internal,
        start: Ts::try_from(1).unwrap(),
        end: Ts::try_from(2).unwrap(),
        attributes: Vec::new(),
        events: Vec::new(),
        links: Vec::new(),
        status: SpanStatus::Unset,
    }
}

#[tokio::test]
async fn a_node_with_no_endpoint_exports_nothing_describes_no_ended_call_and_samples_nothing() {
    let none = |_name: &str| None;
    let spans = start(
        &ObservabilityConfig::default(),
        NodeId::generate(),
        &secrets_of(&none, &no_file),
    )
    .expect("the node starts");
    assert!(spans.ended(SpanDetail::default()).is_none());
    assert_eq!(spans.sampling(), SampleRatio::NEVER);
    assert_eq!(spans.flush(Duration::from_secs(1)).await, Flushed::Done);
}

fn listed() -> Vec<String> {
    vec!["plan".to_owned(), "tags".to_owned()]
}

#[tokio::test]
async fn a_node_with_no_endpoint_lists_no_user_attribute_so_no_call_keeps_one() {
    let none = |_name: &str| None;
    let spans = start(
        &ObservabilityConfig::default(),
        NodeId::generate(),
        &secrets_of(&none, &no_file),
    )
    .expect("the node starts");

    let detail = spans.detail(true, &listed());

    assert_eq!(
        (detail.include_tenant, detail.user_attributes),
        (true, Vec::new())
    );
}

#[tokio::test]
async fn a_node_with_an_endpoint_lists_the_user_attributes_the_config_names() {
    let collector = Collector::grpc().await.expect("a loopback port is free");
    let none = |_name: &str| None;
    let spans = start(
        &configured(collector.endpoint(), 1.0, None),
        NodeId::generate(),
        &secrets_of(&none, &no_file),
    )
    .expect("the node starts");

    let detail = spans.detail(false, &listed());

    assert_eq!(
        (detail.include_tenant, detail.user_attributes),
        (false, listed())
    );
}

#[tokio::test]
async fn a_node_with_an_endpoint_describes_ended_calls_samples_at_the_ratio_and_exports() {
    let collector = Collector::grpc().await.expect("a loopback port is free");
    let none = |_name: &str| None;
    let spans = start(
        &configured(collector.endpoint(), 0.25, None),
        NodeId::generate(),
        &secrets_of(&none, &no_file),
    )
    .expect("the node starts");
    assert!(spans.ended(SpanDetail::default()).is_some());
    assert_eq!(spans.sampling(), SampleRatio::try_from(0.25).unwrap());
    spans.sink().finished(sampled());
    let received = tokio::time::timeout(Duration::from_secs(30), collector.until_exports(1))
        .await
        .expect("the collector is sent the span");
    assert_eq!(received[0].spans[0].name, "ostrel.call");
    assert_eq!(spans.flush(Duration::from_secs(30)).await, Flushed::Done);
}

#[tokio::test]
async fn the_headers_are_read_from_their_secret_reference() {
    let collector = Collector::grpc().await.expect("a loopback port is free");
    let env = |name: &str| (name == "OTLP_HEADERS").then(|| OsString::from("x-token=from-env"));
    let spans = start(
        &configured(
            collector.endpoint(),
            1.0,
            Some(SecretRef::Env("OTLP_HEADERS".to_owned())),
        ),
        NodeId::generate(),
        &secrets_of(&env, &no_file),
    )
    .expect("the node starts");
    spans.sink().finished(sampled());
    let received = tokio::time::timeout(Duration::from_secs(30), collector.until_exports(1))
        .await
        .expect("the collector is sent the span");
    assert!(
        received[0]
            .headers
            .contains(&("x-token".to_owned(), "from-env".to_owned()))
    );
    assert_eq!(spans.flush(Duration::from_secs(30)).await, Flushed::Done);
}

#[tokio::test]
async fn headers_that_cannot_be_read_or_are_malformed_refuse_the_start_without_showing_them() {
    let unset = |_name: &str| None;
    let error = start(
        &configured(
            "http://127.0.0.1:4317".to_owned(),
            1.0,
            Some(SecretRef::Env("OTLP_HEADERS".to_owned())),
        ),
        NodeId::generate(),
        &secrets_of(&unset, &no_file),
    )
    .map(|_spans| ())
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "observability.otlp.headers cannot be read: environment variable `OTLP_HEADERS` is not set"
    );

    let garbage = |_name: &str| Some(OsString::from("hunter2"));
    let error = start(
        &configured(
            "http://127.0.0.1:4317".to_owned(),
            1.0,
            Some(SecretRef::Env("OTLP_HEADERS".to_owned())),
        ),
        NodeId::generate(),
        &secrets_of(&garbage, &no_file),
    )
    .map(|_spans| ())
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "observability.otlp.headers is malformed: entry 1 is not a usable name=value"
    );
}

#[tokio::test(start_paused = true)]
async fn a_flush_ends_at_the_slice_when_the_shutdown_has_longer_left() {
    let spans = NodeSpans::exporting(Silent, NodeId::generate(), SampleRatio::NEVER);
    spans.sink().finished(sampled());
    let started = Instant::now();
    let ends_by = started + Duration::from_secs(60);
    assert_eq!(spans.flush_by(ends_by).await, Flushed::TimedOut);
    assert_eq!(started.elapsed(), DRAIN_FLUSH_SLICE);
}

#[tokio::test(start_paused = true)]
async fn a_flush_ends_when_the_shutdown_does_if_that_is_sooner_than_the_slice() {
    let spans = NodeSpans::exporting(Silent, NodeId::generate(), SampleRatio::NEVER);
    spans.sink().finished(sampled());
    let started = Instant::now();
    let ends_by = started + Duration::from_secs(2);
    assert_eq!(spans.flush_by(ends_by).await, Flushed::TimedOut);
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

/// An exporter that never answers, which these tests bound on the paused clock without a socket.
#[derive(Debug)]
struct Silent;

impl SpanExporter for Silent {
    async fn export(&self, _batch: Vec<SpanData>) -> OTelSdkResult {
        std::future::pending::<()>().await;
        Ok(())
    }
}

/// A move that ends a call, which is all the node needs to reserve room for describing it.
fn call_ended() -> Moved {
    let op = OpId::try_from("acme.orders.v1.Orders/Create").unwrap();
    Moved {
        made: Made::New,
        call: CallMove {
            sampled: true,
            trace_id: Some(String::from("0af7651916cd43dd8448eb211c80319c")),
            op,
            exchange_pattern: ExchangePattern::RequestResponse,
            admitted_at: Ts::UNIX_EPOCH,
            left: CallState::Running,
            entered: CallState::Completed,
            outcome: Some(Outcome::default()),
            led_to: LedTo::Nothing,
        },
        attempts: Vec::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_flush_waits_for_the_ends_still_being_described_before_it_exports() {
    let spans = NodeSpans::exporting(Silent, NodeId::generate(), SampleRatio::NEVER);
    let ended = spans
        .ended(SpanDetail::default())
        .expect("the node exports");
    let describing = ended.start(&call_ended()).expect("there is room");
    let started = Instant::now();

    let (flushed, ()) = tokio::join!(
        async {
            let flushed = spans.flush_by(started + Duration::from_secs(60)).await;
            (flushed, started.elapsed())
        },
        async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            drop(describing);
        }
    );

    assert_eq!(flushed, (Flushed::Done, Duration::from_secs(2)));
}

/// An exporter that answers at once and keeps the names of the spans it was given.
#[derive(Debug, Clone, Default)]
struct Recording(Arc<std::sync::Mutex<Vec<String>>>);

impl SpanExporter for Recording {
    fn export(&self, batch: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> {
        self.0
            .lock()
            .unwrap()
            .extend(batch.into_iter().map(|span| span.name.to_string()));
        std::future::ready(Ok(()))
    }
}

#[tokio::test(start_paused = true)]
async fn a_description_that_stays_held_costs_the_queued_spans_nothing_and_is_counted_lost() {
    let recording = Recording::default();
    let spans = NodeSpans::exporting(recording.clone(), NodeId::generate(), SampleRatio::NEVER);
    spans.sink().finished(sampled());
    spans.sink().finished(sampled());
    let ended = spans
        .ended(SpanDetail::default())
        .expect("the node exports");
    let _held = ended.start(&call_ended()).expect("there is room");
    let started = Instant::now();

    let flushed = spans.flush_by(started + Duration::from_secs(60)).await;

    assert_eq!(
        (
            flushed,
            started.elapsed(),
            recording.0.lock().unwrap().clone()
        ),
        (
            Flushed::TimedOut,
            DRAIN_FLUSH_SLICE / 2,
            vec!["ostrel.call".to_owned(); 2]
        ),
        "the read gets half the slice and the queued spans go out after it"
    );
    assert_eq!(
        spans.export.as_ref().expect("the node exports").dropped(),
        1,
        "the description still held is lost"
    );
}

#[tokio::test(start_paused = true)]
async fn a_flush_gives_up_on_a_description_that_does_not_finish_within_its_slice() {
    let spans = NodeSpans::exporting(Silent, NodeId::generate(), SampleRatio::NEVER);
    let ended = spans
        .ended(SpanDetail::default())
        .expect("the node exports");
    let _describing = ended.start(&call_ended()).expect("there is room");
    let started = Instant::now();

    let flushed = spans.flush_by(started + Duration::from_secs(60)).await;

    assert_eq!(flushed, Flushed::TimedOut);
    assert_eq!(started.elapsed(), DRAIN_FLUSH_SLICE / 2);
}

#[tokio::test]
async fn a_sample_ratio_that_is_not_a_number_from_0_to_1_refuses_the_start_and_is_never_replaced() {
    let none = |_name: &str| None;
    for ratio in [1.5, -0.1, f64::NAN] {
        let error = start(
            &configured("http://127.0.0.1:4317".to_owned(), ratio, None),
            NodeId::generate(),
            &secrets_of(&none, &no_file),
        )
        .map(|_spans| ())
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "observability.otlp.sample_ratio: a sample ratio is a number from 0 to 1, not {ratio}"
            ),
        );
    }
}
