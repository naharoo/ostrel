use std::time::Duration;

use ostrel_backend::types::{
    AttemptResult, CallState, Event, ExpirySubject, Next, Registration, Resolve, ResolveReason,
    ResolveTarget,
};
use ostrel_values::Ts;

use ostrel_backend::types::{Channel, NewCall};

use super::*;
use crate::state::test_support::{
    attempt, claim_request, create, dispatch_to, drain, due, new_call, registration, session, ts,
    with_group_limit,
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

fn claimed_attempts(claimed: &Claimed) -> Vec<AttemptRef> {
    claimed
        .invocations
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
            .invocations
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

    assert_eq!(refused, Claimed::default());
    assert_eq!(claimed_attempts(&held), vec![attempt(call.call_id, 1)]);
    assert_eq!(replayed, Claimed::default());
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
fn a_claim_gives_the_attempt_it_starts_the_span_id_of_its_dispatch_and_the_invocation_carries_it() {
    let mut state = State::default();
    let (r, call) = one_queued(&mut state, |_| {});
    let request = claim_request(&r, "claim-1", 3);

    let claimed = state.claim(request, ts(40)).unwrap();

    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_span_id)
            .collect::<Vec<_>>(),
        vec![crate::state::test_support::span()]
    );
    let record = state.calls.record(&call.call_id, ts(40)).unwrap();
    assert_eq!(
        record.branches[0].attempts[0].span_id,
        crate::state::test_support::span()
    );
}

fn blue() -> OpId {
    crate::state::test_support::op("acme.orders.v1.Orders/Amend")
}

/// A registration of `create` and `blue` in `default` with three attempts of `blue` running in it, five of `create`
/// running in it and two of `create` running in `green`, none of them limited.
struct Busy {
    state: State,
    registration: Registration,
    create_in_default: Vec<AttemptRef>,
    others: Vec<AttemptRef>,
}

fn busy() -> Busy {
    let mut state = State::default();
    let registration =
        crate::state::test_support::roomy_registration("default", &[create(), blue()]);
    state
        .membership
        .register(registration.clone(), ts(0))
        .unwrap();
    let green = crate::state::test_support::roomy_registration("green", &[create()]);
    state.membership.register(green.clone(), ts(0)).unwrap();
    let create_in_default =
        crate::state::test_support::run_many(&mut state, &registration, &create(), 5);
    let mut others = crate::state::test_support::run_many(&mut state, &registration, &blue(), 3);
    others.extend(crate::state::test_support::run_many(
        &mut state,
        &green,
        &create(),
        2,
    ));
    assert_eq!((create_in_default.len(), others.len()), (5, 5));
    state.calls.take_group_place_checks();
    Busy {
        state,
        registration,
        create_in_default,
        others,
    }
}

fn queue_create(state: &mut State, call: &NewCall) {
    state.admit(call.clone(), ts(20)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(3_000)), ts(20))
        .unwrap();
}

fn as_set(attempts: &[AttemptRef]) -> std::collections::HashSet<AttemptRef> {
    attempts.iter().cloned().collect()
}

#[test]
fn a_claim_of_a_call_without_a_group_limit_checks_no_attempt_of_any_group_set() {
    let mut busy = busy();
    let call = new_call(&create(), ts(5_000));
    queue_create(&mut busy.state, &call);

    let claimed = busy
        .state
        .claim(
            claim_request(&busy.registration, "claim-unlimited", 1),
            ts(40),
        )
        .unwrap();

    assert_eq!(claimed_attempts(&claimed), vec![attempt(call.call_id, 1)]);
    assert_eq!(
        busy.state.calls.take_group_place_checks(),
        Vec::new(),
        "no limit asks for the count, so no running attempt is looked up"
    );
}

#[test]
fn a_claim_of_a_call_with_a_group_limit_checks_the_attempts_of_its_op_and_group_only() {
    let mut busy = busy();
    let call = with_group_limit(new_call(&create(), ts(5_000)), 10);
    queue_create(&mut busy.state, &call);

    let claimed = busy
        .state
        .claim(
            claim_request(&busy.registration, "claim-limited", 1),
            ts(40),
        )
        .unwrap();

    assert_eq!(claimed_attempts(&claimed), vec![attempt(call.call_id, 1)]);
    let checked = busy.state.calls.take_group_place_checks();
    assert_eq!(
        as_set(&checked),
        as_set(&busy.create_in_default),
        "exactly the five attempts of the claimed op in the claimer's group are looked up, not the other op's \
         three nor the other group's two ({} others)",
        busy.others.len()
    );
}

fn running_places(state: &State, op: &OpId, group_name: &str) -> usize {
    state
        .places
        .running(op, &crate::state::test_support::group(group_name), |_| true)
}

#[test]
fn the_place_of_an_unlimited_attempt_leaves_the_set_when_a_result_ends_it() {
    let mut busy = busy();
    let ended = busy.create_in_default[0].clone();
    assert_eq!(running_places(&busy.state, &create(), "default"), 5);

    busy.state
        .complete(
            &ended,
            AttemptResult::Ok {
                result: bytes::Bytes::from_static(b"done"),
            },
            &Next::Final,
            ts(50),
        )
        .unwrap();

    assert_eq!(running_places(&busy.state, &create(), "default"), 4);
    assert_eq!(
        running_places(&busy.state, &blue(), "default"),
        3,
        "and no other op's place with it"
    );
}

#[test]
fn the_place_of_an_unlimited_attempt_leaves_the_set_when_a_final_error_ends_it() {
    let mut busy = busy();
    let ended = busy.create_in_default[0].clone();

    busy.state
        .complete(
            &ended,
            crate::state::test_support::app_error_result(false),
            &Next::Final,
            ts(50),
        )
        .unwrap();

    assert_eq!(running_places(&busy.state, &create(), "default"), 4);
    assert_eq!(running_places(&busy.state, &blue(), "default"), 3);
}

#[test]
fn the_place_of_an_unlimited_attempt_leaves_the_set_when_its_error_schedules_a_retry() {
    let mut busy = busy();
    let ended = busy.create_in_default[0].clone();

    busy.state
        .complete(
            &ended,
            crate::state::test_support::app_error_result(true),
            &Next::RetryAt(ts(60)),
            ts(50),
        )
        .unwrap();

    assert_eq!(
        running_places(&busy.state, &create(), "default"),
        4,
        "a retry is a new attempt that waits for its time: the one that failed runs no more"
    );
}

#[test]
fn the_place_of_an_unlimited_attempt_leaves_the_set_when_its_lost_lease_schedules_a_retry() {
    let mut busy = busy();
    let lost = busy.create_in_default[0].clone();

    busy.state
        .resolve(
            &Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(lost),
                next: Next::RetryAt(ts(300)),
            },
            ts(200),
        )
        .unwrap();

    assert_eq!(running_places(&busy.state, &create(), "default"), 4);
}

#[test]
fn the_place_of_an_unlimited_attempt_whose_lease_lapsed_leaves_the_set_when_the_lease_is_lost() {
    let mut busy = busy();
    let lost = busy.create_in_default[0].clone();

    busy.state
        .resolve(
            &Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(lost),
                next: Next::Final,
            },
            ts(200),
        )
        .unwrap();

    assert_eq!(running_places(&busy.state, &create(), "default"), 4);
}

#[test]
fn a_claim_of_a_call_with_a_group_limit_forgets_the_places_of_its_op_whose_lease_lapsed() {
    let mut busy = busy();
    let call = with_group_limit(new_call(&create(), ts(5_000)), 10);
    queue_create(&mut busy.state, &call);
    busy.state
        .membership
        .register(busy.registration.clone(), ts(190))
        .unwrap();

    let claimed = busy
        .state
        .claim(
            claim_request(&busy.registration, "claim-after-the-leases", 1),
            ts(200),
        )
        .unwrap();

    assert_eq!(claimed_attempts(&claimed), vec![attempt(call.call_id, 1)]);
    assert_eq!(
        running_places(&busy.state, &create(), "default"),
        1,
        "the five lapsed attempts are forgotten and the claimed one is the place left"
    );
    assert_eq!(
        running_places(&busy.state, &blue(), "default"),
        3,
        "another op's lapsed places are not this claim's to forget"
    );
}

#[test]
fn a_claim_that_was_made_is_replayed_by_replay_of_and_one_that_was_not_is_not() {
    let mut state = State::default();
    let (r, _call) = one_queued(&mut state, |_| {});
    let request = claim_request(&r, "claim-1", 10);

    assert_eq!(state.replay_of(&request, ts(40)).unwrap(), None);
    let claimed = state.claim(request.clone(), ts(41)).unwrap();
    let replayed = state.replay_of(&request, ts(42)).unwrap();

    assert_eq!(replayed, Some(claimed));
    assert_eq!(
        state
            .replay_of(&claim_request(&r, "claim-2", 10), ts(42))
            .unwrap(),
        None,
        "a claim id nobody used is replayed by nothing"
    );
}

#[test]
fn replay_of_after_the_replay_window_answers_none_and_a_claim_of_another_shape_is_refused() {
    let mut state = State::default();
    let (r, _call) = one_queued(&mut state, |_| {});
    let request = claim_request(&r, "claim-1", 10);
    state.claim(request.clone(), ts(41)).unwrap();
    let other_shape = claim_request(&r, "claim-1", 5);

    assert!(state.replay_of(&other_shape, ts(42)).is_err());
    let past = ts(41 + 60_000_000);
    assert_eq!(state.replay_of(&request, past).unwrap(), None);
}
