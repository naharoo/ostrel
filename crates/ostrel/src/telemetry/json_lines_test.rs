use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tracing_subscriber::layer::SubscriberExt as _;

use ostrel_auth::untrusted::MAX_SHOWN_CHARACTERS;
use ostrel_core::call_log::MAX_LOGGED_LIST_ENTRIES;

use super::*;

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

/// The JSON lines a layer wrote while `emit` ran.
fn lines_of(emit: impl FnOnce()) -> Vec<Value> {
    let captured = Captured::default();
    let subscriber =
        tracing_subscriber::registry().with(JsonLines::new(captured.clone(), Naming::default()));
    crate::test_support::with_logger(subscriber, emit);
    let bytes = captured.0.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8_lossy(&bytes)
        .lines()
        .map(|line| serde_json::from_str(line).expect("every line is a JSON object"))
        .collect()
}

#[test]
fn a_span_named_like_a_call_adds_only_the_standard_fields_it_declares() {
    let lines = lines_of(|| {
        let call = tracing::info_span!("call", call_id = "c_1", payload = "request bytes");
        call.in_scope(|| tracing::info!("inside"));
    });

    let line = lines.first().expect("a line");
    assert_eq!(line["call_id"], "c_1");
    assert_eq!(line.get("payload"), None);
}

#[test]
fn a_signed_integer_of_an_event_keeps_its_type() {
    let lines = lines_of(|| tracing::info!(delta = -5_i64, "moved"));

    assert_eq!(
        lines.first().map(|line| line["delta"].clone()),
        Some(json!(-5))
    );
}

#[test]
fn an_event_without_a_message_has_an_empty_one() {
    let lines = lines_of(|| tracing::info!(count = 1_u32));

    let line = lines.first().expect("a line");
    assert_eq!(line["msg"], "");
    assert_eq!(line["count"], json!(1));
}

#[test]
fn a_value_recorded_later_on_a_span_that_is_not_a_call_reaches_no_line() {
    let lines = lines_of(|| {
        let handler = tracing::info_span!("handler", late = tracing::field::Empty);
        handler.record("late", "a value");
        handler.in_scope(|| tracing::info!("inside"));
    });

    assert_eq!(lines.first().and_then(|line| line.get("late")), None);
}

#[test]
fn the_logger_before_it_is_told_anything_keeps_the_tenant_and_names_no_node() {
    let naming = Naming::default();
    let named = naming.0.read().unwrap_or_else(PoisonError::into_inner);

    assert_eq!(named.node_id, None);
    assert!(named.include_tenant);
}

#[test]
fn a_field_that_names_a_secret_is_logged_without_its_value() {
    let lines = lines_of(|| {
        tracing::info!(
            client_secret = "v1",
            api_key = "v2",
            bearer = "v3",
            bearer_token = "v4",
            private_key = "v5",
            credentials = "v6",
            db_password = "v7",
            signing_secret = "v8",
            "logged"
        );
    });

    let line = lines.first().expect("a line");
    for name in [
        "client_secret",
        "api_key",
        "bearer",
        "bearer_token",
        "private_key",
        "credentials",
        "db_password",
        "signing_secret",
    ] {
        assert_eq!(line[name], "[redacted]", "{name}");
    }
}

#[test]
fn a_field_that_only_looks_like_a_secret_keeps_its_value() {
    let lines = lines_of(|| {
        tracing::info!(
            idempotency_key = "k_1",
            tokens_issued = 3_u64,
            secretary = "s",
            payload_bytes = 12_u64,
            monkey = "m",
            "logged"
        );
    });

    let line = lines.first().expect("a line");
    assert_eq!(line["idempotency_key"], "k_1");
    assert_eq!(line["tokens_issued"], 3);
    assert_eq!(line["secretary"], "s");
    assert_eq!(line["payload_bytes"], 12);
    assert_eq!(line["monkey"], "m");
}

fn line_of_a_call_whose_user_holds(attributes: &Value) -> Value {
    let lines = lines_of(|| {
        let call = tracing::info_span!("call", call_id = "c_1", user_attributes = %attributes);
        call.in_scope(|| tracing::info!("inside"));
    });
    lines.into_iter().next().expect("a line")
}

#[test]
fn a_user_attribute_whose_name_is_never_logged_is_written_without_its_value() {
    let line = line_of_a_call_whose_user_holds(&json!({
        "access_token": "eyJ-secret-value",
        "client_secret": "s3cret",
        "email": "alice@acme.example",
    }));

    assert_eq!(line["user.access_token"], "[redacted]");
    assert_eq!(line["user.client_secret"], "[redacted]");
    assert_eq!(line["user.email"], "alice@acme.example");
    let text = line.to_string();
    assert!(!text.contains("eyJ-secret-value"), "{text}");
    assert!(!text.contains("s3cret"), "{text}");
}

#[test]
fn a_text_attribute_of_a_user_is_cut_to_the_limit_of_a_value_a_token_chose() {
    let limit = MAX_SHOWN_CHARACTERS;
    let at_the_limit = "x".repeat(limit);
    let over_it = "y".repeat(limit + 1);

    let line = line_of_a_call_whose_user_holds(&json!({
        "at_limit": at_the_limit,
        "over": over_it,
        "wide": "é".repeat(limit + 3),
    }));

    assert_eq!(line["user.at_limit"], json!(at_the_limit));
    assert_eq!(line["user.over"], json!(format!("{}…", "y".repeat(limit))));
    assert_eq!(line["user.wide"], json!(format!("{}…", "é".repeat(limit))));
}

#[test]
fn a_list_attribute_of_a_user_is_cut_in_its_entries_and_in_their_number() {
    let limit = MAX_SHOWN_CHARACTERS;
    let long = "z".repeat(limit + 1);
    let cut_long = format!("{}…", "z".repeat(limit));
    let exactly: Vec<String> = (0..MAX_LOGGED_LIST_ENTRIES)
        .map(|n| format!("t{n}"))
        .collect();
    let mut one_more = exactly.clone();
    one_more.push("last".to_owned());

    let line = line_of_a_call_whose_user_holds(&json!({
        "exactly": exactly,
        "one_more": one_more,
        "long_entries": [long],
    }));

    assert_eq!(line["user.exactly"], json!(exactly));
    let mut expected = exactly;
    expected.push("…".to_owned());
    assert_eq!(line["user.one_more"], json!(expected));
    assert_eq!(line["user.long_entries"], json!([cut_long]));
}

#[test]
fn a_boolean_and_an_integer_attribute_of_a_user_are_written_as_they_are() {
    let line = line_of_a_call_whose_user_holds(&json!({ "admin": true, "level": 7 }));

    assert_eq!(line["user.admin"], json!(true));
    assert_eq!(line["user.level"], json!(7));
}

const TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-00f067aa0ba902b7-01";

fn attempt_context(
    call_id: ostrel_gateway_proto::identifiers::CallId,
) -> ostrel_core::call_log::CallLogContext {
    let invocation = ostrel_gateway_proto::ostrel::gateway::v1::TraceContext {
        traceparent: TRACEPARENT.to_owned(),
        ..Default::default()
    };
    ostrel_core::call_log::CallLogContext::of(call_id)
        .op(&"acme.orders.v1.Orders/Create".parse().expect("an op id"))
        .client("orders-app", "acme")
        .attempt(ostrel_gateway_proto::identifiers::AttemptNumber::FIRST)
        .attempt_trace(&invocation)
}

#[test]
fn a_payload_line_is_written_with_its_json_text_unredacted_under_the_context_of_its_call() {
    let lines = lines_of(|| {
        let context = attempt_context(ostrel_gateway_proto::identifiers::CallId::generate());
        context.span().in_scope(|| {
            let json = r#"{"sku":"A-1"}"#;
            tracing::debug!(%json, bytes = 13_usize, "the response payload of a call");
        });
    });

    let line = lines.first().expect("a line");
    assert_eq!(line["json"], r#"{"sku":"A-1"}"#);
    assert_eq!(line["bytes"], 13);
    assert_eq!(line["msg"], "the response payload of a call");
    assert_eq!(line["trace_id"], "0af7651916cd43dd8448eb211c80319c");
    assert_eq!(line["span_id"], "00f067aa0ba902b7");
    assert_eq!(line["op"], "acme.orders.v1.Orders/Create");
    assert_eq!(line["client_id"], "orders-app");
    assert_eq!(line["attempt"], 1);
    assert_eq!(line["tenant"], "acme");
}

#[test]
fn a_line_under_the_context_of_an_edge_and_the_context_of_its_attempt_carries_both_and_the_innermost_wins()
 {
    let attempt_call = ostrel_gateway_proto::identifiers::CallId::generate();
    let lines = lines_of(|| {
        let edge = ostrel_core::call_log::CallLogContext::of(
            ostrel_gateway_proto::identifiers::CallId::generate(),
        )
        .client("orders-app", "acme");
        edge.span().in_scope(|| {
            attempt_context(attempt_call)
                .span()
                .in_scope(|| tracing::info!("inside both"));
        });
    });

    let line = lines.first().expect("a line");
    assert_eq!(line["client_id"], "orders-app");
    assert_eq!(line["trace_id"], "0af7651916cd43dd8448eb211c80319c");
    assert_eq!(line["op"], "acme.orders.v1.Orders/Create");
    assert_eq!(line["attempt"], 1);
    assert_eq!(line["call_id"], attempt_call.to_string());
}
