use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use tracing_subscriber::{Layer, Registry};

use ostrel_auth::cel::Attributes as UserAttributes;

use super::*;
use crate::test_support::caller;

fn span(number: u64) -> SpanId {
    SpanId::from_nonzero(std::num::NonZeroU64::new(number).expect("a span number"))
}

fn logged_trace(call_span: u64) -> LogTrace {
    LogTrace {
        trace_id: TraceId::from_traceparent(TRACEPARENT).expect("a trace id"),
        call_span: span(call_span),
    }
}

const TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

/// What a layer saw of one span: the name and fields it was declared with, and the values recorded on it.
#[derive(Debug, Default, Clone)]
struct SpanSeen {
    id: u64,
    name: &'static str,
    declared: Vec<&'static str>,
    values: BTreeMap<String, String>,
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<SpanSeen>>>);

struct Values<'a>(&'a mut BTreeMap<String, String>);

impl Visit for Values<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_owned(), value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }
}

impl<S: tracing::Subscriber> Layer<S> for Captured {
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, _context: Context<'_, S>) {
        let mut seen = SpanSeen {
            id: id.into_u64(),
            name: attributes.metadata().name(),
            declared: attributes
                .metadata()
                .fields()
                .iter()
                .map(|field| field.name())
                .collect(),
            values: BTreeMap::new(),
        };
        attributes.record(&mut Values(&mut seen.values));
        self.0
            .lock()
            .expect("the capture is not poisoned")
            .push(seen);
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, _context: Context<'_, S>) {
        let mut spans = self.0.lock().expect("the capture is not poisoned");
        if let Some(seen) = spans.iter_mut().find(|seen| seen.id == id.into_u64()) {
            values.record(&mut Values(&mut seen.values));
        }
    }
}

/// The span `build` makes, with whatever `build` records on it, as a layer saw it.
fn seen_span(build: impl FnOnce() -> Span) -> SpanSeen {
    let captured = Captured::default();
    let subscriber = Registry::default().with(captured.clone());
    crate::test_support::with_logger(subscriber, || {
        let span = build();
        drop(span);
    });
    let spans = captured.0.lock().expect("the capture is not poisoned");
    spans.first().cloned().expect("the call span was created")
}

fn call_id() -> CallId {
    CallId::generate()
}

fn op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

fn group() -> GroupName {
    GroupName::try_from("payments").expect("a group name")
}

fn trace(traceparent: &str) -> TraceContext {
    TraceContext {
        traceparent: traceparent.to_owned(),
        ..TraceContext::default()
    }
}

#[test]
fn a_call_span_has_the_name_the_log_formatter_reads() {
    let seen = seen_span(|| CallLogContext::of(call_id()).span());

    assert_eq!(seen.name, SPAN_NAME);
    assert_eq!(SPAN_NAME, "call");
}

#[test]
fn a_call_span_declares_exactly_the_fields_a_log_line_may_carry() {
    let seen = seen_span(|| CallLogContext::of(call_id()).span());

    let mut declared = seen.declared;
    declared.sort_unstable();
    assert_eq!(
        declared,
        [
            "attempt",
            "call_id",
            "client_id",
            "group",
            "op",
            "outcome",
            "span_id",
            "tenant",
            "trace_id",
            "user_attributes",
        ]
    );
    let mut fields = FIELDS;
    fields.sort_unstable();
    assert_eq!(fields.as_slice(), declared.as_slice());
}

#[test]
fn a_context_of_only_a_call_id_records_only_the_call_id() {
    let id = call_id();

    let seen = seen_span(|| CallLogContext::of(id).span());

    assert_eq!(
        seen.values,
        BTreeMap::from([("call_id".to_owned(), id.to_string())])
    );
}

#[test]
fn a_full_context_records_every_field_it_knows() {
    let id = call_id();
    let attempt = AttemptNumber::try_from(2).expect("an attempt number");

    let seen = seen_span(|| {
        CallLogContext::of(id)
            .op(&op())
            .caller(&caller("orders-app", "acme"))
            .in_call_trace(&logged_trace(0xa1))
            .group(&group())
            .attempt(attempt)
            .span()
    });

    assert_eq!(
        seen.values,
        BTreeMap::from([
            ("attempt".to_owned(), "2".to_owned()),
            ("call_id".to_owned(), id.to_string()),
            ("client_id".to_owned(), "orders-app".to_owned()),
            ("group".to_owned(), "payments".to_owned()),
            ("op".to_owned(), "acme.orders.v1.Orders/Create".to_owned()),
            ("span_id".to_owned(), "00000000000000a1".to_owned()),
            ("tenant".to_owned(), "acme".to_owned()),
            (
                "trace_id".to_owned(),
                "0af7651916cd43dd8448eb211c80319c".to_owned()
            ),
        ])
    );
}

#[test]
fn a_call_of_no_tenant_records_no_tenant_field() {
    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .caller(&caller("orders-app", ""))
            .span()
    });

    assert_eq!(seen.values.get("tenant"), None);
}

#[test]
fn a_traceparent_that_is_not_valid_leaves_the_trace_id_out() {
    for traceparent in ["", "00-abc-def-01", "garbage"] {
        let seen = seen_span(|| {
            CallLogContext::of(call_id())
                .attempt_trace(&trace(traceparent))
                .span()
        });

        assert_eq!(
            seen.values.get("trace_id"),
            None,
            "traceparent {traceparent:?}"
        );
    }
}

#[test]
fn an_outcome_is_recorded_under_the_name_the_spec_gives_it() {
    for (outcome, name) in [
        (OutcomeCode::Ok, "OK"),
        (OutcomeCode::DeadlineExceeded, "DEADLINE_EXCEEDED"),
        (OutcomeCode::ResponderLost, "RESPONDER_LOST"),
    ] {
        let seen = seen_span(|| {
            let span = CallLogContext::of(call_id()).span();
            record_outcome(&span, outcome);
            span
        });

        assert_eq!(
            seen.values.get("outcome").map(String::as_str),
            Some(name),
            "outcome {outcome:?}"
        );
    }
}

#[test]
fn no_value_is_ever_recorded_under_a_name_outside_the_standard_fields() {
    let seen = seen_span(|| {
        let span = CallLogContext::of(call_id())
            .op(&op())
            .caller(&caller("orders-app", "acme"))
            .in_call_trace(&logged_trace(0xa1))
            .group(&group())
            .attempt(AttemptNumber::FIRST)
            .span();
        record_outcome(&span, OutcomeCode::Ok);
        span
    });

    for name in seen.values.keys() {
        assert!(FIELDS.contains(&name.as_str()), "{name} is not a field");
    }
}

fn user_with(attributes: &[(&str, AttributeValue)]) -> UserAttributes {
    attributes
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}

fn text(value: &str) -> AttributeValue {
    AttributeValue::String(value.to_owned())
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn the_span_of_a_call_holds_the_attributes_of_its_user_that_are_named_and_no_other() {
    let user = user_with(&[
        ("subject", text("alice-subject")),
        ("email", text("alice@acme.example")),
        ("team", text("payments")),
    ]);

    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .user_attributes(&user, &names(&["email"]))
            .span()
    });

    assert_eq!(
        seen.values.get("user_attributes").map(String::as_str),
        Some(r#"{"email":"alice@acme.example"}"#)
    );
    let everything = format!("{:?}", seen.values);
    assert!(!everything.contains("alice-subject"), "{everything}");
    assert!(!everything.contains("payments"), "{everything}");
}

#[test]
fn naming_no_attribute_leaves_every_attribute_of_the_user_out_of_the_span() {
    let user = user_with(&[("subject", text("alice-subject"))]);

    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .user_attributes(&user, &[])
            .span()
    });

    assert_eq!(seen.values.get("user_attributes"), None);
    assert!(!format!("{:?}", seen.values).contains("alice-subject"));
}

#[test]
fn naming_an_attribute_the_user_does_not_have_records_nothing() {
    let user = user_with(&[("subject", text("alice-subject"))]);

    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .user_attributes(&user, &names(&["email"]))
            .span()
    });

    assert_eq!(seen.values.get("user_attributes"), None);
}

#[test]
fn a_caller_without_a_user_records_no_attribute_whatever_is_named() {
    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .user_attributes(&UserAttributes::default(), &names(&["subject"]))
            .span()
    });

    assert_eq!(seen.values.get("user_attributes"), None);
}

#[test]
fn an_attribute_keeps_its_type_in_the_span() {
    let user = user_with(&[
        ("admin", AttributeValue::Bool(true)),
        ("level", AttributeValue::Int(7)),
        (
            "groups",
            AttributeValue::StringList(vec!["a".to_owned(), "b".to_owned()]),
        ),
    ]);

    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .user_attributes(&user, &names(&["groups", "level", "admin"]))
            .span()
    });

    assert_eq!(
        seen.values.get("user_attributes").map(String::as_str),
        Some(r#"{"admin":true,"groups":["a","b"],"level":7}"#)
    );
}

#[test]
fn a_list_shows_its_first_entries_each_cut_and_a_mark_where_it_left_entries_out() {
    let short: Vec<String> = (0..MAX_LOGGED_LIST_ENTRIES)
        .map(|n| n.to_string())
        .collect();
    let long: Vec<String> = (0..=MAX_LOGGED_LIST_ENTRIES)
        .map(|n| n.to_string())
        .collect();
    let marked = |entries: &[String]| {
        cut_list(
            entries.iter(),
            |entry| entry.to_uppercase(),
            || CUT_MARK.to_owned(),
        )
    };

    assert_eq!(
        marked(&short),
        short,
        "exactly at the limit nothing is left out"
    );
    let mut shown = short;
    shown.push(CUT_MARK.to_owned());
    assert_eq!(marked(&long), shown, "one over the limit");
    assert_eq!(marked(&[]), Vec::<String>::new());
    assert_eq!(
        cut_list(
            ["a".repeat(ostrel_auth::untrusted::MAX_SHOWN_CHARACTERS + 1)].iter(),
            |entry| cut_text(entry),
            || CUT_MARK.to_owned()
        ),
        vec![format!(
            "{}{CUT_MARK}",
            "a".repeat(ostrel_auth::untrusted::MAX_SHOWN_CHARACTERS)
        )]
    );
}

#[test]
fn a_line_of_the_call_itself_carries_the_call_span() {
    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .in_call_trace(&logged_trace(0xa1))
            .span()
    });

    assert_eq!(
        seen.values.get("trace_id").map(String::as_str),
        Some("0af7651916cd43dd8448eb211c80319c")
    );
    assert_eq!(
        seen.values.get("span_id").map(String::as_str),
        Some("00000000000000a1")
    );
}

#[test]
fn a_line_of_an_attempt_carries_the_attempt_span_and_not_the_call_span() {
    let attempt = AttemptNumber::try_from(1).expect("an attempt number");

    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .in_call_trace(&logged_trace(0xa1))
            .attempt(attempt)
            .attempt_span(span(0xb2))
            .span()
    });

    assert_eq!(
        seen.values.get("span_id").map(String::as_str),
        Some("00000000000000b2")
    );
}

#[test]
fn an_attempt_span_without_a_trace_leaves_the_span_id_out() {
    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .attempt_span(span(0xb2))
            .span()
    });

    assert_eq!(seen.values.get("span_id"), None);
    assert_eq!(seen.values.get("trace_id"), None);
}

#[test]
fn the_trace_of_an_invocation_gives_the_trace_and_the_attempt_span() {
    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .attempt_trace(&trace(
                "00-0af7651916cd43dd8448eb211c80319c-00000000000000c3-01",
            ))
            .span()
    });

    assert_eq!(
        seen.values.get("trace_id").map(String::as_str),
        Some("0af7651916cd43dd8448eb211c80319c")
    );
    assert_eq!(
        seen.values.get("span_id").map(String::as_str),
        Some("00000000000000c3")
    );
}

#[test]
fn the_trace_of_an_invocation_that_is_not_valid_gives_neither() {
    let seen = seen_span(|| {
        CallLogContext::of(call_id())
            .attempt_trace(&trace("garbage"))
            .span()
    });

    assert_eq!(seen.values.get("trace_id"), None);
    assert_eq!(seen.values.get("span_id"), None);
}

#[test]
fn the_context_of_an_admitted_call_has_its_op_and_its_trace() {
    let mut admitted = admitted_call();
    admitted.log_trace = Some(logged_trace(0xa1));

    let seen = seen_span(|| CallLogContext::of_admitted(&admitted).span());

    assert_eq!(
        seen.values,
        BTreeMap::from([
            ("call_id".to_owned(), admitted.call_id.to_string()),
            ("op".to_owned(), admitted.op.to_string()),
            ("span_id".to_owned(), "00000000000000a1".to_owned()),
            (
                "trace_id".to_owned(),
                "0af7651916cd43dd8448eb211c80319c".to_owned()
            ),
        ])
    );
}

#[test]
fn the_context_of_an_admitted_call_without_a_trace_has_neither_id() {
    let mut admitted = admitted_call();
    admitted.log_trace = None;

    let seen = seen_span(|| CallLogContext::of_admitted(&admitted).span());

    assert_eq!(seen.values.get("trace_id"), None);
    assert_eq!(seen.values.get("span_id"), None);
}

fn admitted_call() -> AdmittedCall {
    AdmittedCall {
        prefer: None,
        plan: crate::dispatch::DispatchPlan::Unicast,
        call_id: call_id(),
        op: op(),
        revision: 1,
        admitted_at: ts(1),
        deadline: ts(2),
        effective_timeout: std::time::Duration::from_secs(30),
        effective_wait_for_responder: std::time::Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: crate::dispatch::GroupSelection::Any,
        group_limits: ostrel_backend::types::GroupLimits::default(),
        exchange_pattern:
            ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    }
}

fn ts(micros: i64) -> ostrel_gateway_proto::identifiers::Ts {
    ostrel_gateway_proto::identifiers::Ts::try_from(micros).expect("a timestamp")
}
