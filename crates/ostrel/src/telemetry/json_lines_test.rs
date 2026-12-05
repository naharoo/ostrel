use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tracing_subscriber::layer::SubscriberExt as _;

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
    tracing::subscriber::with_default(subscriber, emit);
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
