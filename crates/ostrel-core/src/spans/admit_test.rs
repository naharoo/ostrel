use std::sync::Arc;

use ostrel_auth::cel::AttributeValue;
use ostrel_gateway_proto::identifiers::Ts;

use super::*;
use crate::call_log::{CUT_MARK, MAX_LOGGED_LIST_ENTRIES};
use crate::spans::{RecordingSpans, UserValue};
use crate::test_support::caller;
use crate::trace_context::TraceId;

fn trace() -> AdmitTrace {
    AdmitTrace {
        identity: TraceIdentity {
            trace_id: TraceId::from_traceparent(
                "00-0af7651916cd43dd8448eb211c80319c-00f067aa0ba902b7-01",
            )
            .unwrap(),
            flags: 1,
            state: String::new(),
        },
        span_id: SpanId::try_from([7; 8]).unwrap(),
        parent: None,
    }
}

fn at(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

#[test]
fn the_listed_attributes_of_the_caller_are_on_the_span_in_the_listed_order_unlisted_ones_are_not_and_values_are_cut()
 {
    let mut party = caller("orders-app", "acme");
    for (name, value) in [
        ("plan", AttributeValue::String("gold".to_owned())),
        ("role", AttributeValue::String("admin".to_owned())),
        ("long", AttributeValue::String("x".repeat(10_000))),
        (
            "tags",
            AttributeValue::StringList(
                (0..=MAX_LOGGED_LIST_ENTRIES)
                    .map(|n| n.to_string())
                    .collect(),
            ),
        ),
    ] {
        party.user.insert(name.to_owned(), value);
    }
    let spans = RecordingSpans::default();
    let admitting = AdmitSpans::new(
        Arc::new(spans.clone()),
        SpanDetail {
            include_tenant: false,
            user_attributes: ["tags", "plan", "long", "absent"].map(str::to_owned).into(),
        },
        SampleRatio::NEVER,
    );

    admitting.finished(
        &trace(),
        &AdmitEnd {
            op: None,
            call_id: None,
            outcome: None,
            caller: Some(&party),
            link: None,
        },
        at(1_000_000),
        at(2_500_000),
    );

    let span = spans.taken().remove(0);
    let users: Vec<(&str, &UserValue)> = span
        .attributes
        .iter()
        .filter_map(|attribute| {
            if let SpanAttribute::User(user) = attribute {
                Some((user.name(), user.value()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        users.len(),
        3,
        "role is unlisted and absent is not the user's: {users:?}"
    );
    assert_eq!(users[0].0, "tags");
    let UserValue::Texts(tags) = users[0].1 else {
        panic!("{:?}", users[0]);
    };
    assert_eq!(tags.len(), MAX_LOGGED_LIST_ENTRIES + 1);
    assert_eq!(tags.last().map(String::as_str), Some(CUT_MARK));
    assert_eq!(
        (users[1].0, users[1].1),
        ("plan", &UserValue::Text("gold".to_owned()))
    );
    let (name, UserValue::Text(long)) = users[2] else {
        panic!("{:?}", users[2]);
    };
    assert_eq!(name, "long");
    assert!(
        long.ends_with(CUT_MARK) && long.chars().count() < 10_000,
        "{long}"
    );
}

#[test]
fn the_span_starts_and_ends_at_the_times_it_was_given_and_is_not_the_span_of_the_call() {
    let spans = RecordingSpans::default();
    let admitting = AdmitSpans::new(
        Arc::new(spans.clone()),
        SpanDetail::default(),
        SampleRatio::NEVER,
    );

    admitting.finished(
        &trace(),
        &AdmitEnd {
            op: None,
            call_id: None,
            outcome: None,
            caller: None,
            link: None,
        },
        at(1_000_000),
        at(2_500_000),
    );

    let span = spans.taken().remove(0);
    assert_eq!((span.start, span.end), (at(1_000_000), at(2_500_000)));
    assert_eq!(
        span.span_id,
        SpanId::try_from([7; 8]).unwrap(),
        "the span the trace gave the admission"
    );
    assert_eq!(span.parent_span_id, None);
}
