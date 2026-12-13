//! The raw user token of a call whose op forwards it: kept in a field of the call record of its own, handed to
//! every claimed invocation of the call, and deleted when the call becomes terminal, whatever the ending.

use std::time::Duration;

use bytes::Bytes;
use ostrel_proto::identifiers::{AttemptRef, CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::dedup::{attached, conflicting, idempotent, in_flight};
use super::retrying::{
    by_id, cancel_request, claim_one, deadline_of, fail, of_unclaimed, queue_expired, wait_expired,
};
use super::samples::{
    ATTEMPT_LEASE_TTL, dispatch_to, group, later, new_call, op, redelivery_until, unicast_attempt,
};
use super::scenarios::{
    GROUP, app_error, call_with_stop_grace, call_with_timers, decided, ok_result, record_of, run,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    Admission, AttemptResult, CallState, CancelResult, ClaimRequest, ForwardedToken, Invocation,
    Made, NewCall, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use crate::{Backend, BackendError};

const STOP_GRACE: Duration = Duration::from_secs(5);
const ATTEMPT_TIMEOUT_MS: u64 = 20_000;
const PROGRESS_INTERVAL_MS: u64 = 10_000;

fn create() -> ostrel_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

/// The token of `call_id`: its own, so that no call's token can stand for another's.
pub(crate) fn token_of(call_id: CallId) -> ForwardedToken {
    ForwardedToken::new(Bytes::from(format!(
        "eyJhbGciOiJSUzI1NiJ9.the-payload-of-{call_id}.the-signature-of-{call_id}"
    )))
}

/// `call` carrying the token of its id.
pub(crate) fn with_token(call: NewCall) -> NewCall {
    NewCall {
        forwarded_token: Some(token_of(call.call_id)),
        ..call
    }
}

/// A new call of [`create`] admitted at `admitted_at` whose op forwards the user token.
pub(crate) fn token_call(admitted_at: Ts) -> NewCall {
    with_token(new_call(&create(), admitted_at))
}

/// The call is not terminal and its record holds its token, which is no part of its `init`.
pub(crate) async fn assert_held<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    when: &str,
) -> Result<(), ConformanceError> {
    let record = record_of(backend, &call.call_id).await?;
    assert!(
        !record.state.is_terminal(),
        "{when}: the call has not ended"
    );
    assert_eq!(
        record.forwarded_token,
        Some(token_of(call.call_id)),
        "{when}: the call still holds its token"
    );
    assert_eq!(
        record.init, call.record,
        "{when}: the token is no part of the call's init"
    );
    Ok(())
}

/// The call is terminal, and its record, read back through the port, holds no token.
pub(crate) async fn assert_ended_without_it<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    how: &str,
) -> Result<(), ConformanceError> {
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        record.state,
        CallState::Completed,
        "{how}: the call has ended"
    );
    assert_eq!(
        record.forwarded_token, None,
        "{how}: an ended call holds no token"
    );
    assert_eq!(
        record.init, call.record,
        "{how}: the ending leaves the call's init as it was"
    );
    Ok(())
}

/// What `claim`, sent again, hands out: the invocations of `attempts`, which are those of its first send.
async fn replayed<B: Backend>(
    backend: &FaultyBackend<B>,
    claim: &ClaimRequest,
    attempts: &[AttemptRef],
    when: &str,
) -> Result<Vec<Invocation>, ConformanceError> {
    let claimed = backend.claim_invocations(claim.clone()).await?;
    let handed_out: Vec<AttemptRef> = claimed
        .invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.clone())
        .collect();
    assert_eq!(
        handed_out, attempts,
        "{when}: a claim sent again hands out the invocations of its first send"
    );
    Ok(claimed.invocations)
}

/// A claim sent again while its call runs hands out the invocations with the call's token.
pub(crate) async fn assert_replay_carries_token<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    claim: &ClaimRequest,
    attempts: &[AttemptRef],
    when: &str,
) -> Result<(), ConformanceError> {
    for invocation in replayed(backend, claim, attempts, when).await? {
        assert_eq!(
            invocation.forwarded_token,
            Some(token_of(call.call_id)),
            "{when}: the invocation a claim sent again hands out carries the token of its running call"
        );
    }
    Ok(())
}

/// A claim sent again after its call ended hands out the invocations with no token: the token is unreachable
/// through every port operation that can return one, `call` and `claim_invocations`, once the call is terminal.
pub(crate) async fn assert_replay_carries_none<B: Backend>(
    backend: &FaultyBackend<B>,
    claim: &ClaimRequest,
    attempts: &[AttemptRef],
    when: &str,
) -> Result<(), ConformanceError> {
    for invocation in replayed(backend, claim, attempts, when).await? {
        assert_eq!(
            invocation.forwarded_token, None,
            "{when}: the invocation a claim sent again hands out holds no token of its ended call"
        );
    }
    Ok(())
}

pub async fn f355_a_claim_sent_again_hands_out_the_token_while_its_call_runs_and_none_once_the_call_ended<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (how, result) in [
        ("an OK", ok_result("order 42")),
        ("a declared error that does not retry", app_error(false)),
        (
            "a failure",
            AttemptResult::Failed {
                detail: "handler crashed".to_owned(),
                detail_code: "HANDLER_CRASHED".to_owned(),
            },
        ),
        ("an acknowledged cancel", AttemptResult::Cancelled),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(&fixture, token_call(conformance_start())).await?;
        let attempts = [running.attempt()];
        assert_replay_carries_token(backend, &running.call, &running.claim(), &attempts, how)
            .await?;

        backend
            .complete(&running.attempt(), result, Next::Final)
            .await?;

        assert_ended_without_it(backend, &running.call, how).await?;
        assert_replay_carries_none(backend, &running.claim(), &attempts, how).await?;
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, token_call(conformance_start())).await?;
    let attempts = [running.attempt()];
    fixture.clock().set(running.invocation.lease_expires_at)?;
    applied(
        &backend
            .resolve(of_attempt(
                ResolveReason::AttemptLost,
                &running.attempt(),
                Next::Final,
            ))
            .await?,
        "a lost lease",
    );
    assert_ended_without_it(backend, &running.call, "a lost lease").await?;
    assert_replay_carries_none(backend, &running.claim(), &attempts, "a lost lease").await
}

pub async fn f357_an_admission_that_attached_to_a_held_dedup_record_or_conflicted_with_it_stores_no_call_and_no_token<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let held = run(
        &fixture,
        with_token(idempotent(conformance_start(), "request-a")),
    )
    .await?;
    let attaching = with_token(idempotent(conformance_start(), "request-a"));
    let conflicting_call = with_token(idempotent(conformance_start(), "request-b"));

    let attach_answer = backend.admit(attaching.clone()).await?;
    let conflict_answer = backend.admit(conflicting_call.clone()).await?;
    assert_eq!(attach_answer, attached(&held.call, in_flight()));
    assert_eq!(conflict_answer, conflicting(&held.call));

    for (what, call) in [("attached", &attaching), ("conflicting", &conflicting_call)] {
        assert_eq!(
            backend.call(&call.call_id).await?,
            None,
            "an admission that {what} stores no call, and so no token"
        );
    }
    assert_held(backend, &held.call, "while the holder of the record runs").await?;

    backend
        .complete(&held.attempt(), ok_result("order 42"), Next::Final)
        .await?;
    assert_ended_without_it(backend, &held.call, "the holder's result").await?;
    assert_replay_carries_none(
        backend,
        &held.claim(),
        &[held.attempt()],
        "the holder's result",
    )
    .await?;
    for (what, call, admission) in [
        ("attached", &attaching, &attach_answer),
        ("conflicting", &conflicting_call, &conflict_answer),
    ] {
        assert_eq!(
            backend.call(&call.call_id).await?,
            None,
            "after the holder ended, the call that {what} still does not exist"
        );
        let again = backend.admit(call.clone()).await?;
        assert!(
            same_answer(&again, admission),
            "the {what} admission sent again is answered as a replay: {again:?}"
        );
    }
    Ok(())
}

fn same_answer(again: &Admission, first: &Admission) -> bool {
    matches!(
        (again, first),
        (
            Admission::Attached { call_id: a, made: Made::Replay, .. },
            Admission::Attached { call_id: b, .. }
        ) | (
            Admission::Conflict { call_id: a, made: Made::Replay },
            Admission::Conflict { call_id: b, .. }
        ) if a == b
    )
}

pub async fn f347_a_call_stored_with_a_forwarded_token_hands_it_to_its_claim_and_its_record_and_a_call_without_one_hands_none<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let queued = ConformanceFixture::new(factory).await?;
    let call = token_call(conformance_start());
    super::scenarios::queue(queued.backend(), &call).await?;
    assert_held(queued.backend(), &call, "queued").await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, token_call(conformance_start())).await?;
    assert_eq!(
        running.invocation.forwarded_token,
        Some(token_of(running.call_id())),
        "the claimed invocation carries the call's token"
    );
    assert_held(backend, &running.call, "claimed").await?;

    let plain = run(&fixture, new_call(&create(), conformance_start())).await?;
    assert_eq!(
        plain.invocation.forwarded_token, None,
        "a call stored without a token hands none to its claim"
    );
    assert_eq!(
        record_of(backend, &plain.call_id()).await?.forwarded_token,
        None,
        "a call stored without a token holds none"
    );

    let empty = NewCall {
        forwarded_token: Some(ForwardedToken::new(Bytes::new())),
        ..new_call(&create(), conformance_start())
    };
    let refused = backend.admit(empty.clone()).await;
    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "an empty token is invalid: {refused:?}"
    );
    assert_eq!(
        backend.call(&empty.call_id).await?,
        None,
        "a refused admission writes nothing"
    );
    Ok(())
}

pub async fn f348_a_call_holds_its_token_while_it_waits_backs_off_or_is_redelivered<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let waiting = ConformanceFixture::new(factory).await?;
    let call = token_call(conformance_start());
    waiting.backend().admit(call.clone()).await?;
    assert_held(waiting.backend(), &call, "admitted").await?;
    waiting
        .backend()
        .wait(&call.call_id, later(conformance_start(), STOP_GRACE), None)
        .await?;
    assert_eq!(
        record_of(waiting.backend(), &call.call_id).await?.state,
        CallState::Waiting
    );
    assert_held(waiting.backend(), &call, "waiting for a responder").await?;

    let backing_off = ConformanceFixture::new(factory).await?;
    let running = run(&backing_off, token_call(conformance_start())).await?;
    backing_off
        .backend()
        .complete(
            &running.attempt(),
            app_error(true),
            Next::RetryAt(later(conformance_start(), STOP_GRACE)),
        )
        .await?;
    assert_eq!(
        record_of(backing_off.backend(), &running.call_id())
            .await?
            .state,
        CallState::Backoff
    );
    assert_held(backing_off.backend(), &running.call, "backing off").await?;

    let redelivered = ConformanceFixture::new(factory).await?;
    let backend = redelivered.backend();
    let running = run(&redelivered, token_call(conformance_start())).await?;
    backend
        .complete(
            &running.attempt(),
            app_error(true),
            redelivery_until(running.call.deadline),
        )
        .await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.state,
        CallState::Queued
    );
    assert_held(backend, &running.call, "redelivered and queued").await?;
    let second = claim_one(backend, &running.responder, "second", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the redelivered attempt is claimed",
        })?;
    assert_eq!(
        second.forwarded_token,
        Some(token_of(running.call_id())),
        "the redelivered attempt carries the token the first one did"
    );
    assert_held(backend, &running.call, "claimed again").await
}

pub async fn f349_a_forwarded_token_is_deleted_when_a_result_completes_the_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (how, result) in [
        ("an OK", ok_result("order 42")),
        ("a declared error that does not retry", app_error(false)),
        (
            "a failure",
            AttemptResult::Failed {
                detail: "handler crashed".to_owned(),
                detail_code: "HANDLER_CRASHED".to_owned(),
            },
        ),
        ("an acknowledged cancel", AttemptResult::Cancelled),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(&fixture, token_call(conformance_start())).await?;
        assert_held(backend, &running.call, how).await?;

        backend
            .complete(&running.attempt(), result, Next::Final)
            .await?;

        assert_ended_without_it(backend, &running.call, how).await?;
    }
    Ok(())
}

pub async fn f350_a_forwarded_token_is_deleted_when_a_cancel_ends_the_call_at_once_or_the_responder_acknowledges_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let unclaimed = ConformanceFixture::new(factory).await?;
    let backend = unclaimed.backend();
    let call = token_call(conformance_start());
    super::scenarios::queue(backend, &call).await?;
    assert_held(backend, &call, "queued").await?;
    assert!(matches!(
        backend
            .cancel(by_id(call.call_id), cancel_request())
            .await?,
        CancelResult::Finished { .. }
    ));
    assert_ended_without_it(backend, &call, "a cancel of a call nobody claimed").await?;

    let running = ConformanceFixture::new(factory).await?;
    let backend = running.backend();
    let claimed = run(&running, token_call(conformance_start())).await?;
    assert!(matches!(
        backend
            .cancel(by_id(claimed.call_id()), cancel_request())
            .await?,
        CancelResult::Stopping { .. }
    ));
    assert_held(backend, &claimed.call, "while the attempt stops").await?;
    backend
        .complete(&claimed.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    assert_ended_without_it(backend, &claimed.call, "an acknowledged cancel").await
}

fn of_attempt(reason: ResolveReason, attempt: &AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    }
}

fn stop(code: OutcomeCode, detail_code: &str) -> Next {
    Next::Stop {
        pending_outcome: decided(code, detail_code),
    }
}

fn applied(transition: &Transition, what: &str) {
    assert!(
        matches!(transition, Transition::Applied(_)),
        "{what} applies: {transition:?}"
    );
}

pub async fn f351_a_forwarded_token_is_deleted_when_a_resolution_ends_the_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_deadline_ends_a_call_nobody_claimed(factory).await?;
    a_queue_expiry_ends_a_call_nobody_claimed(factory).await?;
    a_failure_ends_an_unclaimed_attempt(factory).await?;
    a_wait_that_ended_ends_a_call_with_no_responder(factory).await?;
    a_lost_lease_ends_the_attempt_and_the_call(factory).await?;
    an_ignored_cancel_ends_at_the_stop_grace(factory).await?;
    for (how, timer, millis, pending) in [
        (
            "an attempt timeout",
            ResolveReason::AttemptTimedOut,
            ATTEMPT_TIMEOUT_MS,
            stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
        ),
        (
            "a missed progress report",
            ResolveReason::ProgressMissed,
            PROGRESS_INTERVAL_MS,
            stop(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
        ),
    ] {
        a_timer_stops_the_attempt_and_its_end_ends_the_call(factory, how, timer, millis, pending)
            .await?;
    }
    a_deadline_stops_the_attempt_and_its_end_ends_the_call(factory).await
}

async fn a_deadline_ends_a_call_nobody_claimed<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = token_call(conformance_start());
    super::scenarios::queue(backend, &call).await?;
    fixture.clock().set(call.deadline)?;

    applied(
        &backend.resolve(deadline_of(call.call_id)).await?,
        "the deadline of a call nobody claimed",
    );

    assert_ended_without_it(backend, &call, "the deadline of a call nobody claimed").await
}

async fn a_queue_expiry_ends_a_call_nobody_claimed<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = token_call(conformance_start());
    let queue_expires_at = later(conformance_start(), STOP_GRACE);
    backend.admit(call.clone()).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), queue_expires_at))
        .await?;
    fixture.clock().set(queue_expires_at)?;

    applied(
        &backend
            .resolve(queue_expired(
                &unicast_attempt(call.call_id, 1),
                OutcomeCode::NoResponders,
                Next::Final,
            ))
            .await?,
        "the queue expiry of an invocation nobody claimed",
    );

    assert_ended_without_it(backend, &call, "a queue expiry").await
}

async fn a_failure_ends_an_unclaimed_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = token_call(conformance_start());
    backend.admit(call.clone()).await?;

    applied(
        &backend
            .resolve(of_unclaimed(
                fail(OutcomeCode::NoResponders, ""),
                call.call_id,
                1,
                Next::Final,
            ))
            .await?,
        "the failure of an unclaimed attempt",
    );

    assert_ended_without_it(backend, &call, "the failure of an unclaimed attempt").await
}

async fn a_wait_that_ended_ends_a_call_with_no_responder<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = token_call(conformance_start());
    backend.admit(call.clone()).await?;
    let until = later(conformance_start(), STOP_GRACE);
    backend.wait(&call.call_id, until, None).await?;
    fixture.clock().set(until)?;

    applied(
        &backend
            .resolve(wait_expired(call.call_id, Next::Final))
            .await?,
        "the end of a wait",
    );

    assert_ended_without_it(backend, &call, "the end of a wait").await
}

async fn a_lost_lease_ends_the_attempt_and_the_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, token_call(conformance_start())).await?;
    fixture.clock().set(running.invocation.lease_expires_at)?;

    applied(
        &backend
            .resolve(of_attempt(
                ResolveReason::AttemptLost,
                &running.attempt(),
                Next::Final,
            ))
            .await?,
        "a lost lease",
    );

    assert_ended_without_it(backend, &running.call, "a lost lease").await
}

async fn an_ignored_cancel_ends_at_the_stop_grace<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = with_token(call_with_stop_grace(backend, &create(), STOP_GRACE).await?);
    let running = run(&fixture, call).await?;
    let cancelled_at = backend.now().await?;
    backend
        .cancel(by_id(running.call_id()), cancel_request())
        .await?;
    assert_held(
        backend,
        &running.call,
        "while the attempt ignores the cancel",
    )
    .await?;
    fixture.clock().set(later(cancelled_at, STOP_GRACE))?;

    applied(
        &backend
            .resolve(of_attempt(
                ResolveReason::StopGraceExpired,
                &running.attempt(),
                Next::Final,
            ))
            .await?,
        "the end of the stop grace",
    );

    assert_ended_without_it(backend, &running.call, "the end of the stop grace").await
}

async fn a_timer_stops_the_attempt_and_its_end_ends_the_call<F: BackendFactory>(
    factory: &F,
    how: &str,
    timer: ResolveReason,
    millis: u64,
    pending: Next,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = with_token(
        call_with_timers(
            backend,
            &create(),
            Some(ATTEMPT_TIMEOUT_MS),
            Some(PROGRESS_INTERVAL_MS),
        )
        .await?,
    );
    let running = run(&fixture, call).await?;
    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_millis(millis)))?;

    applied(
        &backend
            .resolve(of_attempt(timer, &running.attempt(), pending))
            .await?,
        how,
    );
    assert_held(backend, &running.call, how).await?;
    backend
        .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;

    assert_ended_without_it(backend, &running.call, how).await
}

async fn a_deadline_stops_the_attempt_and_its_end_ends_the_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, token_call(conformance_start())).await?;
    fixture.clock().set(running.call.deadline)?;

    applied(
        &backend.resolve(deadline_of(running.call_id())).await?,
        "the deadline of a running call",
    );
    backend
        .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;

    assert_ended_without_it(backend, &running.call, "the deadline of a running call").await
}

pub async fn f354_an_ended_call_stays_without_its_token_when_its_admission_its_result_or_its_ending_is_sent_again<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, token_call(conformance_start())).await?;
    assert_held(backend, &running.call, "claimed").await?;
    backend
        .complete(&running.attempt(), ok_result("order 42"), Next::Final)
        .await?;
    assert_ended_without_it(backend, &running.call, "the call's result").await?;

    backend
        .complete(&running.attempt(), ok_result("order 42"), Next::Final)
        .await?;
    assert_ended_without_it(backend, &running.call, "the result sent again").await?;

    backend.admit(running.call.clone()).await?;
    assert_ended_without_it(backend, &running.call, "the admission sent again").await?;

    backend
        .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    backend
        .cancel(by_id(running.call_id()), cancel_request())
        .await?;
    assert_ended_without_it(backend, &running.call, "a cancel of the ended call").await?;
    assert!(
        claim_one(
            backend,
            &running.responder,
            "after-the-end",
            ATTEMPT_LEASE_TTL
        )
        .await?
        .is_none(),
        "no claim hands out an invocation of an ended call"
    );

    let plain = run(&fixture, new_call(&create(), conformance_start())).await?;
    backend
        .complete(&plain.attempt(), ok_result("order 43"), Next::Final)
        .await?;
    let record = record_of(backend, &plain.call_id()).await?;
    assert_eq!(
        (record.state, record.forwarded_token),
        (CallState::Completed, None),
        "a call that never had a token ends without one and without error"
    );
    Ok(())
}
