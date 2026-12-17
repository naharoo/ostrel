use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::codes::OutcomeCode;
use crate::responder::attributes::AttributeValue;
use crate::responder::test_support::{CALL, DEADLINE, attempt, built, captured, details, identity};
use crate::test_support::at;

#[test]
fn a_context_exposes_the_types_of_the_call() {
    let details = CallDetails {
        request_type: "acme.orders.v1.CreateOrder".to_owned(),
        response_type: "acme.orders.v1.Order".to_owned(),
        ..details()
    };

    let ctx = built(details).ctx;

    assert_eq!(ctx.request_type(), "acme.orders.v1.CreateOrder");
    assert_eq!(ctx.response_type(), "acme.orders.v1.Order");
}

#[test]
fn a_context_of_a_call_whose_types_the_node_could_not_read_has_empty_type_names() {
    let ctx = built(details()).ctx;

    assert_eq!((ctx.request_type(), ctx.response_type()), ("", ""));
}

#[test]
fn a_context_tells_a_handler_what_the_invocation_told_the_runtime() {
    let details = CallDetails {
        attempt: attempt(CALL, 3),
        idempotency_key: Some("order-7".to_owned()),
        metadata: BTreeMap::from([("x-ostrel-meta-region".to_owned(), "eu".to_owned())]),
        user: Some(identity("alice")),
        tenant: "acme".to_owned(),
        forwarded_token: Some(ForwardedToken::new("jwt-of-alice".to_owned())),
        ..details()
    };

    let ctx = built(details).ctx;

    assert_eq!(ctx.call_id().to_string(), CALL);
    assert_eq!(ctx.attempt().get(), 3);
    assert_eq!(ctx.idempotency_key(), Some("order-7"));
    assert_eq!(ctx.deadline(), at(DEADLINE));
    assert_eq!(ctx.client().id(), "billing-worker");
    assert_eq!(ctx.user().map(Identity::id), Some("alice"));
    assert_eq!(ctx.tenant(), "acme");
    assert_eq!(
        ctx.metadata()
            .get("x-ostrel-meta-region")
            .map(String::as_str),
        Some("eu")
    );
    assert_eq!(
        ctx.forwarded_token().map(ForwardedToken::expose),
        Some("jwt-of-alice")
    );
}

#[test]
fn a_context_of_a_call_with_no_key_no_user_and_no_token_says_so() {
    let ctx = built(details()).ctx;

    assert_eq!(ctx.idempotency_key(), None);
    assert!(ctx.user().is_none());
    assert_eq!(ctx.tenant(), "");
    assert!(ctx.metadata().is_empty());
    assert!(ctx.forwarded_token().is_none());
}

#[test]
fn an_identity_tells_its_id_its_labels_and_its_attributes() {
    let attributes = std::collections::HashMap::from([(
        "team".to_owned(),
        ostrel_proto::ostrel::gateway::v1::AttributeValue {
            kind: Some(
                ostrel_proto::ostrel::gateway::v1::attribute_value::Kind::StringValue(
                    "billing".to_owned(),
                ),
            ),
        },
    )]);

    let identity = Identity::new(
        "billing-worker".to_owned(),
        BTreeMap::from([("env".to_owned(), "prod".to_owned())]),
        attributes,
    );

    assert_eq!(identity.id(), "billing-worker");
    assert_eq!(
        identity.labels(),
        &BTreeMap::from([("env".to_owned(), "prod".to_owned())])
    );
    let team = identity
        .attributes()
        .and_then(|attributes| attributes.get("team"))
        .and_then(AttributeValue::as_str);
    assert_eq!(team, Some("billing"));
    assert_eq!(identity.attributes().map(Attributes::len), Some(1));
}

#[test]
fn an_identity_the_node_sent_no_attributes_for_has_none() {
    let identity = Identity::new(
        "billing-worker".to_owned(),
        BTreeMap::new(),
        std::collections::HashMap::new(),
    );

    assert_eq!(identity.attributes(), None);
}

#[test]
fn the_token_a_call_forwards_is_never_printed() {
    let token = ForwardedToken::new("jwt-of-alice".to_owned());

    assert_eq!(format!("{token:?}"), "ForwardedToken(<redacted>)");
}

#[test]
fn a_context_is_not_cancelled_until_the_runtime_stops_the_attempt() {
    let built = built(details());

    assert!(!built.ctx.is_cancelled());
    assert_eq!(built.ctx.cancellation(), None);
}

#[test]
fn a_context_tells_the_attempt_deadline_apart_from_the_deadline_of_the_call() {
    let details = CallDetails {
        deadline: at(DEADLINE),
        attempt_deadline: Some(at(DEADLINE - 5)),
        ..details()
    };

    let ctx = built(details).ctx;

    assert_eq!(ctx.deadline(), at(DEADLINE));
    assert_eq!(ctx.attempt_deadline(), Some(at(DEADLINE - 5)));
}

#[test]
fn a_context_of_a_call_whose_attempts_have_no_timeout_has_no_attempt_deadline() {
    let ctx = built(details()).ctx;

    assert_eq!(ctx.attempt_deadline(), None);
}

#[test]
fn a_context_lists_the_errors_the_op_declares_in_the_order_the_node_sent_them() {
    let details = CallDetails {
        declared_errors: vec![
            "acme.orders.v1.OrderAlreadyExists".to_owned(),
            "acme.orders.v1.InsufficientStock".to_owned(),
        ],
        ..details()
    };

    let ctx = built(details).ctx;

    assert_eq!(
        ctx.declared_errors(),
        [
            "acme.orders.v1.OrderAlreadyExists",
            "acme.orders.v1.InsufficientStock"
        ]
    );
}

#[test]
fn a_context_of_an_op_that_declares_no_error_lists_none() {
    let ctx = built(details()).ctx;

    assert_eq!(ctx.declared_errors(), [] as [String; 0]);
}

#[test]
fn the_error_a_handler_returns_to_report_its_cancellation_is_one_whatever_the_op_declares() {
    let built = built(details());
    built.stop.send_replace(Some(Cancelled::Requested {
        reason: "the customer gave up".to_owned(),
    }));

    let cancelled: HandlerError<std::convert::Infallible> = built.ctx.cancelled_error();

    assert_eq!(cancelled, HandlerError::cancelled());
}

#[test]
fn the_error_that_reports_a_cancellation_is_the_same_when_nothing_cancelled_the_attempt() {
    let built = built(details());
    assert!(!built.ctx.is_cancelled());

    let cancelled: HandlerError<std::convert::Infallible> = built.ctx.cancelled_error();

    assert_eq!(cancelled, HandlerError::cancelled());
}

#[test]
fn a_context_reports_why_the_attempt_was_stopped() {
    let built = built(details());
    let why = Cancelled::Requested {
        reason: "the customer gave up".to_owned(),
    };

    built.stop.send_replace(Some(why.clone()));

    assert!(built.ctx.is_cancelled());
    assert_eq!(built.ctx.cancellation(), Some(why));
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_cancel_ends_when_the_attempt_is_stopped() {
    let built = built(details());
    let waiting = tokio::spawn({
        let ctx = built.ctx.clone();
        async move { ctx.cancelled().await }
    });

    built.stop.send_replace(Some(Cancelled::DeadlinePassed));

    assert_eq!(
        waiting.await.expect("the waiting task ran"),
        Cancelled::DeadlinePassed
    );
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_cancel_of_an_attempt_that_runs_on_never_ends() {
    let built = built(details());

    tokio::select! {
        stopped = built.ctx.cancelled() => panic!("an attempt that runs on was stopped: {stopped}"),
        () = tokio::time::sleep(Duration::from_secs(3600)) => {}
    }
}

#[test]
fn every_way_an_attempt_is_stopped_says_why() {
    assert_eq!(
        Cancelled::Requested {
            reason: "the customer gave up".to_owned()
        }
        .to_string(),
        "the call was cancelled: the customer gave up"
    );
    assert_eq!(
        Cancelled::Requested {
            reason: String::new()
        }
        .to_string(),
        "the call was cancelled"
    );
    assert_eq!(
        Cancelled::DeadlinePassed.to_string(),
        "the attempt's deadline passed"
    );
    assert_eq!(
        Cancelled::Gone.to_string(),
        "the attempt has ended on the node"
    );
    assert_eq!(
        Cancelled::DrainTimeout.to_string(),
        "the responder's drain timeout passed"
    );
}

#[test]
fn progress_is_held_for_the_runtime_and_wakes_it() {
    let built = built(details());

    built.ctx.progress(Some(40), "exporting");

    assert_eq!(
        built.progress.take(),
        Some(Progress {
            percent: Some(40),
            message: "exporting".to_owned()
        })
    );
    assert_eq!(built.progress.take(), None);
}

#[tokio::test(start_paused = true)]
async fn progress_wakes_the_session_that_waits_to_send_it() {
    let built = built(details());
    let woken = tokio::spawn({
        let woken = Arc::clone(&built.woken);
        async move { woken.notified().await }
    });
    tokio::task::yield_now().await;

    built.ctx.progress(None, "exporting");

    woken.await.expect("the session was woken");
}

#[test]
fn a_later_progress_replaces_one_that_was_not_sent_yet() {
    let built = built(details());
    built.ctx.progress(Some(10), "one");

    built.ctx.progress(Some(20), "two");

    assert_eq!(
        built.progress.take(),
        Some(Progress {
            percent: Some(20),
            message: "two".to_owned()
        })
    );
}

#[test]
fn progress_of_a_hundred_percent_is_held_and_one_more_is_dropped() {
    let built = built(details());

    built.ctx.progress(Some(100), "");
    built.ctx.progress(Some(101), "refused");

    assert_eq!(
        built.progress.take(),
        Some(Progress {
            percent: Some(100),
            message: String::new()
        })
    );
    assert_eq!(built.progress.take(), None);
}

#[test]
fn a_progress_message_of_256_characters_is_held_and_one_more_is_dropped() {
    let built = built(details());
    let longest = "é".repeat(256);

    built.ctx.progress(None, &longest);
    built.ctx.progress(Some(50), &"é".repeat(257));

    assert_eq!(
        built.progress.take(),
        Some(Progress {
            percent: None,
            message: longest
        })
    );
}

#[test]
fn a_refused_progress_leaves_what_was_held_untouched() {
    let built = built(details());
    built.ctx.progress(Some(10), "kept");

    built.ctx.progress(Some(200), "refused");

    assert_eq!(
        built.progress.take(),
        Some(Progress {
            percent: Some(10),
            message: "kept".to_owned()
        })
    );
}

#[test]
fn what_a_progress_is_refused_for_is_said_in_words() {
    let built = built(details());

    assert_eq!(
        built.ctx.try_progress(Some(101), ""),
        Err(ProgressError::PercentOver100 { percent: 101 })
    );
    assert_eq!(
        built.ctx.try_progress(None, &"é".repeat(257)),
        Err(ProgressError::MessageTooLong { characters: 257 })
    );
    assert_eq!(
        ProgressError::PercentOver100 { percent: 101 }.to_string(),
        "a progress of 101 percent is more than 100"
    );
    assert_eq!(
        ProgressError::MessageTooLong { characters: 257 }.to_string(),
        "a progress message of 257 characters is longer than the 256 allowed"
    );
}

#[test]
fn the_first_refused_progress_of_an_invocation_is_logged_and_the_later_ones_are_not() {
    let (logs, _guard) = captured();
    let built = built(details());

    built.ctx.progress(Some(101), "");
    built.ctx.progress(Some(102), "");
    built.ctx.progress(None, &"é".repeat(257));

    let dropped: Vec<String> = logs
        .text()
        .lines()
        .filter(|line| line.contains("progress report"))
        .map(str::to_owned)
        .collect();
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(
        dropped
            .iter()
            .all(|line| line.contains("a progress of 101 percent is more than 100")),
        "{dropped:?}"
    );
}

#[test]
fn every_invocation_logs_its_own_first_refused_progress() {
    let (logs, _guard) = captured();
    let first = built(details());
    let second = built(details());

    first.ctx.progress(Some(101), "");
    second.ctx.progress(Some(101), "");
    first.ctx.progress(Some(101), "");

    assert_eq!(
        logs.text()
            .lines()
            .filter(|line| line.contains("progress report"))
            .count(),
        2
    );
}

#[test]
fn an_accepted_progress_logs_nothing() {
    let (logs, _guard) = captured();
    let built = built(details());

    built.ctx.progress(Some(100), "");

    assert_eq!(logs.text(), "");
}

#[tokio::test(start_paused = true)]
async fn a_context_whose_attempt_the_runtime_forgot_is_told_the_attempt_is_gone() {
    let built = built(details());
    let ctx = built.ctx.clone();
    drop(built);

    tokio::select! {
        why = ctx.cancelled() => assert_eq!(why, Cancelled::Gone),
        () = tokio::time::sleep(Duration::from_secs(3600)) => {
            panic!("the context of a forgotten attempt waits for a stop nothing will send")
        }
    }
}

#[test]
fn the_reasons_a_stream_was_stopped_say_what_ended_it() {
    assert_eq!(
        Cancelled::StreamEnded {
            code: OutcomeCode::DeadlineExceeded,
            detail_code: "IDLE_TIMEOUT".to_owned()
        }
        .to_string(),
        "the node ended the stream: DEADLINE_EXCEEDED (IDLE_TIMEOUT)"
    );
    assert_eq!(
        Cancelled::StreamEnded {
            code: OutcomeCode::StreamInterrupted,
            detail_code: String::new()
        }
        .to_string(),
        "the node ended the stream: STREAM_INTERRUPTED"
    );
    assert_eq!(
        Cancelled::SessionLost.to_string(),
        "the session that carried the stream was lost"
    );
}
