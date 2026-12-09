use std::time::Duration;

use ostrel_backend::types::{CallState, Event, ExpirySubject, Registration};
use ostrel_proto::identifiers::Ts;

use ostrel_backend::types::{Channel, NewCall};

use super::*;
use crate::state::test_support::{
    attempt, claim_request, create, dispatch_to, drain, due, new_call, registration, session, ts,
};

/// A registration of `create` in `default` for Session `s1`, registered at 0, and one call queued for it.
fn one_queued(state: &mut State, change: impl FnOnce(&mut NewCall)) -> (Registration, NewCall) {
    let r = registration("s1", "default", &[create()]);
    state.membership.register(r.clone(), ts(0)).unwrap();
    let mut call = new_call(&create(), ts(5_000));
    change(&mut call);
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(3_000)), ts(0))
        .unwrap();
    (r, call)
}

fn claimed_attempts(invocations: &[Invocation]) -> Vec<AttemptRef> {
    invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.clone())
        .collect()
}

#[test]
fn a_claim_starts_the_queued_attempt_with_its_entries_and_publishes_that_the_call_runs() {
    let mut state = State::default();
    let (r, call) = one_queued(&mut state, |call| {
        let policy = call.record.policy.as_mut().unwrap();
        policy.attempt_timeout_ms = Some(2);
        policy.progress_interval_ms = Some(1);
    });
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let claimed = state
        .claim(claim_request(&r, "claim-1", 5), ts(40))
        .unwrap();

    let running = ExpirySubject::Attempt(attempt(call.call_id, 1));
    assert_eq!(claimed_attempts(&claimed), vec![attempt(call.call_id, 1)]);
    assert_eq!(
        claimed
            .iter()
            .map(|i| i.lease_expires_at)
            .collect::<Vec<_>>(),
        vec![ts(140)]
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Running,
        }]
    );
    assert_eq!(due(&mut state, ExpiryKind::Queue, ts(3_000)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptLease, ts(139)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptLease, ts(140)),
        vec![running.clone()]
    );
    assert_eq!(due(&mut state, ExpiryKind::Progress, ts(1_039)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Progress, ts(1_040)),
        vec![running.clone()]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptTimeout, ts(2_039)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptTimeout, ts(2_040)),
        vec![running]
    );
}

#[test]
fn a_call_without_attempt_timers_gets_only_an_attempt_lease() {
    let mut state = State::default();
    let (r, _call) = one_queued(&mut state, |_unchanged| {});

    state
        .claim(claim_request(&r, "claim-1", 5), ts(40))
        .unwrap();

    let end_of_time = Ts::try_from(i64::MAX - 1).unwrap();
    assert_eq!(
        due(&mut state, ExpiryKind::Progress, end_of_time),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptTimeout, end_of_time),
        Vec::new()
    );
}

#[test]
fn an_attempt_timer_beyond_backend_time_never_comes_due() {
    let mut state = State::default();
    let (r, call) = one_queued(&mut state, |call| {
        call.record.policy.as_mut().unwrap().attempt_timeout_ms = Some(u64::MAX);
    });

    let claimed = state
        .claim(claim_request(&r, "claim-1", 5), ts(40))
        .unwrap();

    assert_eq!(claimed_attempts(&claimed), vec![attempt(call.call_id, 1)]);
    assert_eq!(
        due(
            &mut state,
            ExpiryKind::AttemptTimeout,
            Ts::try_from(i64::MAX - 1).unwrap()
        ),
        Vec::new()
    );
}

#[test]
fn a_claim_of_no_invocation_is_rejected() {
    let mut state = State::default();
    let (r, _call) = one_queued(&mut state, |_unchanged| {});

    let error = state
        .claim(claim_request(&r, "claim-1", 0), ts(40))
        .unwrap_err();

    assert_eq!(error, ClaimError::NoInvocations);
    assert_eq!(
        error.to_string(),
        "a claim needs a max of at least one invocation"
    );
    assert!(
        matches!(BackendError::from(error), BackendError::Invalid { detail } if detail == "a claim needs a max of at least one invocation")
    );
}

#[test]
fn an_unrepresentable_lease_ttl_is_rejected_before_anything_is_claimed() {
    let mut state = State::default();
    let (r, call) = one_queued(&mut state, |_unchanged| {});
    let request = ClaimRequest {
        lease_ttl: Duration::ZERO,
        ..claim_request(&r, "claim-1", 5)
    };

    let error = state.claim(request, ts(40)).unwrap_err();

    assert_eq!(error, ClaimError::LeaseTtl(TtlError::Zero));
    assert!(
        matches!(BackendError::from(error), BackendError::Invalid { detail } if detail == "the attempt lease is unusable: a ttl must be longer than zero")
    );
    assert_eq!(
        claimed_attempts(
            &state
                .claim(claim_request(&r, "claim-2", 5), ts(40))
                .unwrap()
        ),
        vec![attempt(call.call_id, 1)]
    );
}

#[test]
fn a_claim_by_a_session_not_holding_the_registration_takes_nothing_and_is_remembered() {
    let mut state = State::default();
    let (r, call) = one_queued(&mut state, |_unchanged| {});
    let foreign = ClaimRequest {
        session_id: session("s2"),
        ..claim_request(&r, "claim-1", 5)
    };

    let refused = state.claim(foreign.clone(), ts(40)).unwrap();
    let held = state
        .claim(claim_request(&r, "claim-2", 5), ts(40))
        .unwrap();
    let replayed = state.claim(foreign, ts(41)).unwrap();

    assert_eq!(refused, Vec::new());
    assert_eq!(claimed_attempts(&held), vec![attempt(call.call_id, 1)]);
    assert_eq!(replayed, Vec::new());
}

#[test]
fn a_replayed_claim_returns_its_invocations_and_starts_nothing_more() {
    let mut state = State::default();
    let (r, first) = one_queued(&mut state, |_unchanged| {});
    let second = new_call(&create(), ts(5_000));
    state.admit(second.clone(), ts(0)).unwrap();
    state
        .dispatch(&second.call_id, &dispatch_to("default", ts(3_000)), ts(0))
        .unwrap();
    let request = claim_request(&r, "claim-1", 1);
    let claimed = state.claim(request.clone(), ts(40)).unwrap();

    let replayed = state.claim(request, ts(50)).unwrap();

    assert_eq!(replayed, claimed);
    assert_eq!(claimed_attempts(&replayed), vec![attempt(first.call_id, 1)]);
    assert_eq!(
        claimed_attempts(
            &state
                .claim(claim_request(&r, "claim-2", 5), ts(50))
                .unwrap()
        ),
        vec![attempt(second.call_id, 1)]
    );
}

#[test]
fn a_claim_id_reused_for_another_claim_is_a_conflict() {
    let mut state = State::default();
    let (r, _call) = one_queued(&mut state, |_unchanged| {});
    state
        .claim(claim_request(&r, "claim-1", 5), ts(40))
        .unwrap();

    let error = state
        .claim(claim_request(&r, "claim-1", 4), ts(41))
        .unwrap_err();

    assert!(
        matches!(BackendError::from(error), BackendError::Conflict { detail } if detail == "claim claim-1 was made as another claim")
    );
}

#[test]
fn a_claim_gives_each_attempt_it_starts_the_next_span_id_and_the_invocation_carries_it() {
    let mut state = State::default();
    let (r, call) = one_queued(&mut state, |_| {});
    let request = claim_request(&r, "claim-1", 3);

    let claimed = state.claim(request.clone(), ts(40)).unwrap();

    assert_eq!(
        claimed
            .iter()
            .map(|invocation| invocation.attempt_span_id)
            .collect::<Vec<_>>(),
        vec![Some(request.attempt_span_ids[0])]
    );
    let record = state.calls.record(&call.call_id, ts(40)).unwrap();
    assert_eq!(
        record.branches[0].attempts[0].span_id,
        Some(request.attempt_span_ids[0])
    );
}

#[test]
fn a_claim_with_too_few_or_repeated_span_ids_is_refused_before_it_takes_anything() {
    let mut state = State::default();
    let (r, call) = one_queued(&mut state, |_| {});
    let few = ClaimRequest {
        attempt_span_ids: Vec::new(),
        ..claim_request(&r, "claim-1", 1)
    };
    let one = claim_request(&r, "claim-2", 2).attempt_span_ids[0];
    let repeated = ClaimRequest {
        attempt_span_ids: vec![one, one],
        ..claim_request(&r, "claim-2", 2)
    };

    assert_eq!(
        state.claim(few, ts(40)),
        Err(ClaimError::SpanIds(ClaimSpanIdsError::Count {
            max: 1,
            given: 0
        }))
    );
    assert_eq!(
        state.claim(repeated, ts(40)),
        Err(ClaimError::SpanIds(ClaimSpanIdsError::Repeated {
            span_id: one
        }))
    );
    assert_eq!(
        state.calls.record(&call.call_id, ts(40)).unwrap().state,
        CallState::Queued
    );
}
