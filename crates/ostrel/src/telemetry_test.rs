use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use ostrel_config::{MetricsConfig, OtlpConfig, OtlpProtocol};
use ostrel_core::call_log::{CallLogContext, record_outcome};
use ostrel_proto::identifiers::{AttemptNumber, CallId, GroupName, OpId};
use ostrel_proto::ostrel::gateway::v1::{OutcomeCode, TraceContext};
use serde_json::{Value, json};

use super::*;

const TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

/// Every test runs in a process of its own, so installing the logger here installs it once.
#[test]
fn the_logger_is_installed_in_the_format_the_command_line_asks_for() {
    assert!(
        install(LogFormat::Text, LogLevel::Debug).is_ok(),
        "the text logger installs"
    );
    assert!(
        install(LogFormat::Json, LogLevel::Info).is_err(),
        "a process installs one logger"
    );
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .expect("the capture is not poisoned")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl MakeWriter<'_> for Captured {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

/// The text a logger wrote while `emit` ran.
fn written(level: LevelFilter, emit: impl FnOnce()) -> String {
    let captured = Captured::default();
    tracing::subscriber::with_default(json_subscriber(level, captured.clone()), emit);
    let bytes = captured.0.lock().expect("the capture is not poisoned");
    String::from_utf8(bytes.clone()).expect("the logger writes text")
}

/// The JSON lines a logger wrote while `emit` ran.
fn logged(emit: impl FnOnce()) -> Vec<Value> {
    written(LevelFilter::TRACE, emit)
        .lines()
        .map(|line| serde_json::from_str(line).expect("every line is a JSON object"))
        .collect()
}

fn keys(line: &Value) -> BTreeSet<&str> {
    line.as_object()
        .expect("a line is an object")
        .keys()
        .map(String::as_str)
        .collect()
}

fn op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

fn call_span(call_id: CallId) -> tracing::Span {
    CallLogContext::of(call_id)
        .op(&op())
        .caller("orders-app", "acme")
        .trace(&TraceContext {
            traceparent: TRACEPARENT.to_owned(),
            ..TraceContext::default()
        })
        .group(&GroupName::try_from("payments").expect("a group name"))
        .attempt(AttemptNumber::FIRST)
        .span()
}

#[test]
fn a_line_has_the_standard_fields_and_nothing_else() {
    let lines = logged(|| tracing::info!("a node is up"));

    assert_eq!(lines.len(), 1);
    let line = lines.first().expect("a line");
    assert_eq!(keys(line), BTreeSet::from(["level", "msg", "target", "ts"]));
    assert_eq!(line["level"], "INFO");
    assert_eq!(line["msg"], "a node is up");
    assert_eq!(
        line["target"], "ostrel::telemetry::telemetry_test",
        "the module the event was logged from"
    );
    let ts = line["ts"].as_str().expect("a timestamp text");
    assert!(
        ts.contains('T') && ts.ends_with('Z'),
        "{ts} is an RFC 3339 instant in UTC"
    );
}

#[test]
fn the_fields_of_an_event_are_flattened_into_its_line_with_their_types() {
    let lines = logged(|| {
        tracing::warn!(
            reason = "no group",
            retries = 3_u32,
            fatal = false,
            "refused"
        )
    });

    let line = lines.first().expect("a line");
    assert_eq!(line["level"], "WARN");
    assert_eq!(line["msg"], "refused");
    assert_eq!(line["reason"], "no group");
    assert_eq!(line["retries"], json!(3));
    assert_eq!(line["fatal"], json!(false));
}

#[test]
fn a_message_with_a_line_break_is_still_one_line() {
    let written = written(LevelFilter::TRACE, || tracing::info!("one\nand two"));

    assert_eq!(written.lines().count(), 1);
    assert!(written.ends_with('\n'));
}

#[test]
fn an_event_below_the_level_is_not_written() {
    let written = written(LevelFilter::INFO, || {
        tracing::debug!("noise");
        tracing::info!("signal");
    });

    assert_eq!(written.lines().count(), 1);
    assert!(written.contains("signal"));
}

#[test]
fn a_line_names_its_node_once_the_node_is_named() {
    let node = NodeId::generate();

    let lines = logged(|| {
        tracing::info!("before");
        assert!(announce_node(node, &LogsConfig::default()));
        tracing::info!("after");
    });

    assert_eq!(lines.first().and_then(|line| line.get("node_id")), None);
    assert_eq!(
        lines.get(1).map(|line| line["node_id"].clone()),
        Some(json!(node.to_string()))
    );
}

#[test]
fn naming_a_node_is_refused_by_a_logger_that_is_not_the_json_one() {
    let text = fmt::Subscriber::builder().with_writer(io::sink).finish();

    let named = tracing::subscriber::with_default(text, || {
        announce_node(NodeId::generate(), &LogsConfig::default())
    });

    assert!(!named);
}

#[test]
fn a_line_in_call_context_carries_every_field_of_the_call() {
    let call_id = CallId::generate();
    let span = call_span(call_id);
    record_outcome(&span, OutcomeCode::Ok);

    let lines = logged(|| span.in_scope(|| tracing::info!("handled")));

    let line = lines.first().expect("a line");
    assert_eq!(
        keys(line),
        BTreeSet::from([
            "attempt",
            "call_id",
            "client_id",
            "group",
            "level",
            "msg",
            "op",
            "outcome",
            "target",
            "tenant",
            "trace_id",
            "ts"
        ])
    );
    assert_eq!(line["call_id"], json!(call_id.to_string()));
    assert_eq!(line["op"], "acme.orders.v1.Orders/Create");
    assert_eq!(line["group"], "payments");
    assert_eq!(line["attempt"], json!(1));
    assert_eq!(line["client_id"], "orders-app");
    assert_eq!(line["tenant"], "acme");
    assert_eq!(line["trace_id"], "0af7651916cd43dd8448eb211c80319c");
    assert_eq!(line["outcome"], "OK");
}

#[test]
fn an_outcome_recorded_after_a_line_was_logged_is_on_the_lines_after_it() {
    let span = call_span(CallId::generate());

    let lines = logged(|| {
        span.in_scope(|| tracing::info!("running"));
        record_outcome(&span, OutcomeCode::DeadlineExceeded);
        span.in_scope(|| tracing::info!("ended"));
    });

    assert_eq!(lines.first().and_then(|line| line.get("outcome")), None);
    assert_eq!(
        lines.get(1).map(|line| line["outcome"].clone()),
        Some(json!("DEADLINE_EXCEEDED"))
    );
}

#[test]
fn a_line_outside_call_context_carries_no_field_of_a_call() {
    let span = call_span(CallId::generate());

    let lines = logged(|| {
        span.in_scope(|| tracing::info!("inside"));
        tracing::info!("outside");
    });

    assert_eq!(
        lines.get(1).map(keys),
        Some(BTreeSet::from(["level", "msg", "target", "ts"]))
    );
}

#[test]
fn the_innermost_call_span_decides_a_field_both_spans_set() {
    let outer = CallId::generate();
    let inner = CallId::generate();

    let lines = logged(|| {
        call_span(outer).in_scope(|| call_span(inner).in_scope(|| tracing::info!("nested")));
    });

    assert_eq!(
        lines.first().map(|line| line["call_id"].clone()),
        Some(json!(inner.to_string()))
    );
}

#[test]
fn the_tenant_is_left_out_of_a_line_where_the_config_leaves_it_out() {
    let span = call_span(CallId::generate());

    let lines = logged(|| {
        assert!(announce_node(
            NodeId::generate(),
            &LogsConfig {
                include_tenant: false
            }
        ));
        span.in_scope(|| tracing::info!("handled"));
    });

    let line = lines.first().expect("a line");
    assert_eq!(line.get("tenant"), None);
    assert_eq!(
        line["client_id"], "orders-app",
        "the rest of the context stays"
    );
}

#[test]
fn a_span_that_is_not_a_call_adds_nothing_to_a_line() {
    let lines = logged(|| {
        let other = tracing::info_span!("handler", payload = "request bytes", call_id = "c_forged");
        other.in_scope(|| tracing::info!("inside"));
    });

    assert_eq!(
        lines.first().map(keys),
        Some(BTreeSet::from(["level", "msg", "target", "ts"]))
    );
}

#[test]
fn a_field_named_like_a_payload_or_a_token_is_logged_without_its_value() {
    let written = written(LevelFilter::TRACE, || {
        tracing::info!(
            payload = "the request bytes",
            client_token = "the bearer token",
            authorization = "Bearer the bearer token",
            "call received"
        );
    });

    let line: Value = serde_json::from_str(written.trim_end()).expect("a JSON line");
    assert_eq!(line["payload"], "[redacted]");
    assert_eq!(line["client_token"], "[redacted]");
    assert_eq!(line["authorization"], "[redacted]");
    assert!(!written.contains("the request bytes"), "{written}");
    assert!(!written.contains("the bearer token"), "{written}");
}

#[test]
fn an_event_cannot_overwrite_a_standard_field() {
    let lines = logged(|| tracing::info!(ts = "yesterday", node_id = "n_forged", "forging"));

    let line = lines.first().expect("a line");
    assert_ne!(line["ts"], "yesterday");
    assert_eq!(
        line.get("node_id"),
        None,
        "no node is named, and an event cannot name one"
    );
}

fn otlp() -> OtlpConfig {
    OtlpConfig {
        endpoint: "http://collector:4317".to_owned(),
        protocol: OtlpProtocol::Grpc,
        headers: None,
        sample_ratio: 1.0,
    }
}

#[test]
fn a_configured_otlp_endpoint_is_warned_about_because_nothing_is_exported() {
    let lines = logged(|| {
        warn_about_unsupported(&ObservabilityConfig {
            otlp: Some(otlp()),
            ..ObservabilityConfig::default()
        });
    });

    assert_eq!(lines.len(), 1);
    let line = lines.first().expect("a line");
    assert_eq!(line["level"], "WARN");
    assert_eq!(
        line["msg"],
        "observability.otlp is configured, and this release exports no spans: nothing is sent to its endpoint"
    );
}

#[test]
fn exemplars_that_are_turned_on_are_warned_about_because_none_are_attached() {
    let lines = logged(|| {
        warn_about_unsupported(&ObservabilityConfig {
            metrics: MetricsConfig {
                exemplars: true,
                ..MetricsConfig::default()
            },
            ..ObservabilityConfig::default()
        });
    });

    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines.first().map(|line| line["msg"].clone()),
        Some(json!(
            "observability.metrics.exemplars is on, and this release attaches no exemplars to its metrics"
        ))
    );
}

#[test]
fn a_config_that_asks_for_nothing_unsupported_is_not_warned_about() {
    let lines = logged(|| warn_about_unsupported(&ObservabilityConfig::default()));

    assert_eq!(lines.len(), 0);
}
