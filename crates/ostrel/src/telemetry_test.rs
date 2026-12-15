use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_auth::cel::{Attributes, ClientIdentity};
use ostrel_config::{MetricsConfig, OtlpConfig, OtlpProtocol};
use ostrel_core::admission::caller::Caller;
use ostrel_core::call_log::{CallLogContext, record_outcome};
use ostrel_proto::identifiers::{AttemptNumber, CallId, GroupName, OpId};
use ostrel_proto::ostrel::gateway::v1::{OutcomeCode, TraceContext};
use serde_json::{Value, json};

use super::*;

const TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
    crate::test_support::with_logger(json_subscriber(level, captured.clone()), emit);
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

fn orders_app() -> Caller {
    Caller {
        client: ClientIdentity {
            id: "orders-app".to_owned(),
            labels: BTreeMap::new(),
        },
        user: Attributes::default(),
        tenant: "acme".to_owned(),
        anonymous: false,
    }
}

fn call_span(call_id: CallId) -> tracing::Span {
    CallLogContext::of(call_id)
        .op(&op())
        .caller(&orders_app())
        .attempt_trace(&TraceContext {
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
        );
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

    let named = crate::test_support::with_logger(text, || {
        announce_node(NodeId::generate(), &LogsConfig::default())
    });

    assert!(!named);
}

#[test]
fn a_line_in_call_context_carries_every_field_of_the_call() {
    let call_id = CallId::generate();

    let lines = logged(|| {
        let span = call_span(call_id);
        record_outcome(&span, OutcomeCode::Ok);
        span.in_scope(|| tracing::info!("handled"));
    });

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
            "span_id",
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
    assert_eq!(line["span_id"], "b7ad6b7169203331");
    assert_eq!(line["outcome"], "OK");
}

#[test]
fn an_outcome_recorded_after_a_line_was_logged_is_on_the_lines_after_it() {
    let lines = logged(|| {
        let span = call_span(CallId::generate());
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
    let lines = logged(|| {
        call_span(CallId::generate()).in_scope(|| tracing::info!("inside"));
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
    let lines = logged(|| {
        assert!(announce_node(
            NodeId::generate(),
            &LogsConfig {
                include_tenant: false
            }
        ));
        call_span(CallId::generate()).in_scope(|| tracing::info!("handled"));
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
fn a_configured_otlp_endpoint_is_not_warned_about_because_spans_are_exported() {
    let lines = logged(|| {
        warn_about_unsupported(&ObservabilityConfig {
            otlp: Some(otlp()),
            metrics: MetricsConfig {
                exemplars: true,
                ..MetricsConfig::default()
            },
            ..ObservabilityConfig::default()
        });
    });

    assert_eq!(lines.len(), 1, "only the exemplars are warned about");
    assert!(
        lines[0]["msg"]
            .as_str()
            .unwrap()
            .starts_with("observability.metrics.exemplars")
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

fn user(attributes: &[(&str, &str)]) -> Caller {
    Caller {
        user: attributes
            .iter()
            .map(|(name, value)| {
                (
                    (*name).to_owned(),
                    ostrel_auth::cel::AttributeValue::String((*value).to_owned()),
                )
            })
            .collect(),
        ..orders_app()
    }
}

fn line_of_a_call_of(caller: &Caller, named: &[&str]) -> Value {
    let named: Vec<String> = named.iter().map(|name| (*name).to_owned()).collect();
    let mut lines = logged(|| {
        CallLogContext::of(CallId::generate())
            .caller(caller)
            .user_attributes(&caller.user, &named)
            .span()
            .in_scope(|| tracing::info!("handled"));
    });
    assert_eq!(lines.len(), 1);
    lines.remove(0)
}

#[test]
fn a_line_of_a_call_carries_the_attributes_of_its_user_that_the_config_names_and_no_other() {
    let caller = user(&[
        ("subject", "alice-subject"),
        ("email", "alice@acme.example"),
        ("team", "payments"),
    ]);

    let line = line_of_a_call_of(&caller, &["email"]);

    assert_eq!(line["user.email"], "alice@acme.example");
    assert_eq!(
        keys(&line),
        BTreeSet::from([
            "call_id",
            "client_id",
            "level",
            "msg",
            "target",
            "tenant",
            "ts",
            "user.email"
        ])
    );
    let text = line.to_string();
    assert!(!text.contains("alice-subject"), "{text}");
    assert!(!text.contains("payments"), "{text}");
}

#[test]
fn a_line_of_a_call_carries_no_attribute_of_its_user_where_the_config_names_none() {
    let line = line_of_a_call_of(&user(&[("subject", "alice-subject")]), &[]);

    assert!(
        keys(&line).iter().all(|key| !key.starts_with("user")),
        "{line}"
    );
    assert!(!line.to_string().contains("alice-subject"), "{line}");
}

#[test]
fn a_line_of_a_call_carries_nothing_for_a_named_attribute_its_user_does_not_have() {
    let line = line_of_a_call_of(&user(&[("subject", "alice-subject")]), &["email"]);

    assert!(
        keys(&line).iter().all(|key| !key.starts_with("user")),
        "{line}"
    );
    assert!(!line.to_string().contains("alice-subject"), "{line}");
}

#[test]
fn a_line_inside_two_calls_carries_the_attributes_of_the_user_of_each_call_it_is_in() {
    let first = user(&[("email", "alice@acme.example")]);
    let second = user(&[("email", "bob@acme.example")]);
    let named = vec!["email".to_owned()];

    let lines = logged(|| {
        let outer = CallLogContext::of(CallId::generate())
            .user_attributes(&first.user, &named)
            .span();
        let inner = CallLogContext::of(CallId::generate())
            .user_attributes(&second.user, &named)
            .span();
        outer.in_scope(|| tracing::info!("outer"));
        inner.in_scope(|| tracing::info!("inner"));
    });

    assert_eq!(lines[0]["user.email"], "alice@acme.example");
    assert_eq!(lines[1]["user.email"], "bob@acme.example");
}

#[test]
fn an_event_cannot_forge_the_attributes_of_a_user_with_a_field_of_its_own() {
    let lines = logged(|| tracing::info!(user_attributes = "{\"email\":\"forged\"}", "forged"));

    assert!(
        keys(&lines[0]).iter().all(|key| !key.starts_with("user.")),
        "{lines:?}"
    );
}

#[test]
fn each_op_that_forwards_its_token_unencrypted_is_warned_of_once_by_name() {
    let ops = [
        op(),
        "acme.orders.v1.Orders/Cancel".parse().expect("an op id"),
    ];

    let lines = logged(|| warn_about_unencrypted_token_forwarding(&ops));

    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines
            .iter()
            .map(|line| (line["level"].clone(), line["op"].clone()))
            .collect::<Vec<_>>(),
        [
            (json!("WARN"), json!("acme.orders.v1.Orders/Create")),
            (json!("WARN"), json!("acme.orders.v1.Orders/Cancel"))
        ]
    );
    assert_eq!(
        lines[0]["msg"],
        "this op forwards the user token of each call and the cluster has no crypto.payload_encryption provider, so the token is kept unencrypted in the Backend until the call ends"
    );
}

#[test]
fn no_op_that_forwards_its_token_means_no_warning() {
    let lines = logged(|| {
        warn_about_unencrypted_token_forwarding(&[]);
        tracing::info!("the logger is live");
    });

    assert_eq!(
        lines
            .iter()
            .map(|line| line["msg"].clone())
            .collect::<Vec<_>>(),
        [json!("the logger is live")]
    );
}
