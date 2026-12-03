use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use super::*;

fn later() -> Ts {
    Ts::try_from(2_000_000).unwrap()
}

fn cancelled() -> Outcome {
    Outcome {
        code: OutcomeCode::Cancelled.into(),
        ..Outcome::default()
    }
}

#[test]
fn final_ends_the_attempt() {
    assert!(Next::Final.ends_attempt());
}

#[test]
fn final_keeps_the_current_attempt() {
    assert!(!Next::Final.advances_current_attempt());
}

#[test]
fn retry_at_ends_the_attempt() {
    assert!(Next::RetryAt(later()).ends_attempt());
}

#[test]
fn retry_at_advances_the_current_attempt() {
    assert!(Next::RetryAt(later()).advances_current_attempt());
}

#[test]
fn redeliver_ends_the_attempt() {
    let next = Next::Redeliver {
        queue_expires_at: later(),
    };

    assert!(next.ends_attempt());
}

#[test]
fn redeliver_advances_the_current_attempt() {
    let next = Next::Redeliver {
        queue_expires_at: later(),
    };

    assert!(next.advances_current_attempt());
}

#[test]
fn stop_keeps_the_attempt_live() {
    let next = Next::Stop {
        pending_outcome: cancelled(),
    };

    assert!(!next.ends_attempt());
}

#[test]
fn stop_keeps_the_current_attempt() {
    let next = Next::Stop {
        pending_outcome: cancelled(),
    };

    assert!(!next.advances_current_attempt());
}

#[test]
fn stop_and_retry_at_keeps_the_attempt_live() {
    assert!(!Next::StopAndRetryAt(later()).ends_attempt());
}

#[test]
fn stop_and_retry_at_advances_the_current_attempt() {
    assert!(Next::StopAndRetryAt(later()).advances_current_attempt());
}
