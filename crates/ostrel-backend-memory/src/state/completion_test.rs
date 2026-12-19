use bytes::Bytes;
use ostrel_backend::types::{CallState, Channel, Event, ExpiryKind};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::Outcome;

use super::*;
use ostrel_backend::types::{AppErrorBlobError, Completion};

use crate::state::test_support::{
    BEFORE_EXPIRY, LEASE_ENDS, attempt, create, drain, due, malformed_app_error_result, new_call,
    run, ts,
};

fn ok() -> AttemptResult {
    AttemptResult::Ok {
        result: Bytes::from_static(b"done"),
    }
}

#[test]
fn a_retry_or_redelivery_follows_a_result_that_does_not_win() {
    let failed = AttemptResult::Failed {
        detail: "boom".to_owned(),
        detail_code: "BOOM".to_owned(),
    };
    for (next, entered) in [
        (Next::RetryAt(ts(100)), CallState::Backoff),
        (
            Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at: ts(100),
            },
            CallState::Queued,
        ),
    ] {
        let mut state = State::default();
        let call = new_call(&create(), ts(5_000));
        run(&mut state, &call);

        let completion = state.complete(&attempt(call.call_id, 1), failed.clone(), &next, ts(20));

        assert!(
            matches!(
                completion,
                Ok(Completion::Accepted {
                    is_final: false,
                    ..
                })
            ),
            "{next:?}: {completion:?}"
        );
        assert_eq!(
            state
                .calls
                .record(&call.call_id, BEFORE_EXPIRY)
                .map(|record| record.state),
            Some(entered),
            "{next:?}"
        );
    }
}

#[test]
fn a_stop_continuation_is_rejected_as_a_result_ends_its_attempt() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);
    for keeps_live in [
        Next::Stop {
            pending_outcome: Outcome::default(),
        },
        Next::StopAndRetryAt(ts(100)),
    ] {
        assert_eq!(
            state.complete(&attempt(call.call_id, 1), ok(), &keeps_live, ts(20)),
            Err(CompleteError::KeepsAttemptLive),
            "{keeps_live:?}"
        );
    }
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .map(|record| record.state),
        Some(CallState::Running)
    );
}

#[test]
fn completion_errors_keep_their_backend_error() {
    assert!(matches!(
        BackendError::from(CompleteError::KeepsAttemptLive),
        BackendError::Invalid { detail }
            if detail == "a result ends its attempt, so its continuation cannot keep it live (Next::Stop, Next::StopAndRetryAt)"
    ));
}

#[test]
fn a_result_for_an_unknown_call_is_gone() {
    let mut state = State::default();

    assert_eq!(
        state.complete(&attempt(CallId::generate(), 1), ok(), &Next::Final, ts(20)),
        Ok(Completion::Gone)
    );
}

#[test]
fn a_result_completes_the_call_releases_its_entries_and_publishes() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let completion = state.complete(&attempt(call.call_id, 1), ok(), &Next::Final, ts(20));

    assert!(matches!(
        completion,
        Ok(Completion::Accepted { is_final: true, .. })
    ));
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .map(|record| record.state),
        Some(CallState::Completed)
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        }]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptLease, ts(LEASE_ENDS)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(5_000)),
        Vec::new()
    );
}

#[test]
fn an_answered_replay_publishes_nothing() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);
    state
        .complete(&attempt(call.call_id, 1), ok(), &Next::Final, ts(20))
        .unwrap();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let replayed = state.complete(&attempt(call.call_id, 1), ok(), &Next::Final, ts(30));

    assert!(matches!(
        replayed,
        Ok(Completion::Accepted { is_final: true, .. })
    ));
    assert_eq!(drain(&mut events), Vec::new());
}

#[test]
fn a_malformed_app_error_is_refused_before_anything_changes() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);
    let before = state.calls.record(&call.call_id, BEFORE_EXPIRY);

    let refused = state.complete(
        &attempt(call.call_id, 1),
        malformed_app_error_result(),
        &Next::Final,
        ts(20),
    );

    assert_eq!(
        refused,
        Err(CompleteError::AppError(AppErrorBlobError::Undecodable))
    );
    assert_eq!(state.calls.record(&call.call_id, BEFORE_EXPIRY), before);
}

#[test]
fn a_malformed_app_error_is_an_invalid_request() {
    assert!(matches!(
        BackendError::from(CompleteError::AppError(AppErrorBlobError::NoType)),
        BackendError::Invalid { detail } if detail == "an app error blob names no error type"
    ));
}
