use ostrel_backend::types::{MAX_BACKEND_TIME_MICROS, Next, NextError, SpanId};
use ostrel_gateway_proto::ostrel::gateway::v1::Outcome;
use ostrel_values::Ts;

use super::*;

fn at(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn span() -> SpanId {
    SpanId::try_from([1, 2, 3, 4, 5, 6, 7, 8]).unwrap()
}

#[test]
fn a_final_continuation_names_no_time_and_no_span() {
    let continuation = Continuation::of(&Next::Final).unwrap();

    assert_eq!(continuation.kind(), "final");
    assert_eq!(continuation.at(), None);
    assert_eq!(continuation.span(), "");
}

#[test]
fn a_stop_names_no_time_whatever_outcome_it_carries() {
    let next = Next::Stop {
        pending_outcome: Outcome::default(),
    };

    let continuation = Continuation::of(&next).unwrap();

    assert_eq!(continuation.kind(), "stop");
    assert_eq!(continuation.at(), None);
}

#[test]
fn a_retry_names_the_time_it_is_due_in_microseconds() {
    let continuation = Continuation::of(&Next::RetryAt(at(1_500))).unwrap();

    assert_eq!(continuation.kind(), "retry");
    assert_eq!(continuation.at(), Some(1_500));
    assert_eq!(continuation.span(), "");
}

#[test]
fn a_stop_and_retry_names_the_time_it_is_due_in_microseconds() {
    let continuation = Continuation::of(&Next::StopAndRetryAt(at(2_500))).unwrap();

    assert_eq!(continuation.kind(), "stop_retry");
    assert_eq!(continuation.at(), Some(2_500));
}

#[test]
fn a_redelivery_names_the_queue_expiry_and_the_span_of_its_dispatch() {
    let span_id = span();
    let next = Next::Redeliver {
        queue_expires_at: at(3_500),
        span_id,
    };

    let continuation = Continuation::of(&next).unwrap();

    assert_eq!(continuation.kind(), "redeliver");
    assert_eq!(continuation.at(), Some(3_500));
    assert_eq!(continuation.span(), span_id.to_string());
}

#[test]
fn a_continuation_beyond_the_time_range_is_refused_with_the_time_it_named() {
    let beyond = at(MAX_BACKEND_TIME_MICROS + 1);

    assert_eq!(
        Continuation::of(&Next::RetryAt(beyond)),
        Err(NextError::BeyondTimeRange { at: beyond })
    );
}
