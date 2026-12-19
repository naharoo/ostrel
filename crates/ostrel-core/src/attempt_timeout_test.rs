use std::time::Duration;

use crate::dispatch::retry_timers::RetryTimers;
use crate::payload_seal::PayloadSeal;
use bytes::Bytes;
use ostrel_backend::types::{
    AttemptResult, CallState, CancelReason, CancelResult, Channel, Event, ExpiryId, ExpiryKind,
    ExpirySubject, Next, Resolve, ResolveReason, ResolveTarget,
};
use ostrel_backend::{BackendError, Clock as _};
use ostrel_gateway_proto::identifiers::Branch;
use ostrel_gateway_proto::ostrel::RetryOn;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::PolicySnapshot;
use ostrel_values::Ts;

use super::*;
use crate::admission::caller::Caller;
use crate::attachments::CallRefused;
use crate::call_authz::CallAuthz;
use crate::call_deadline::reach_deadline;
use crate::cancellation::Cancellations;
use crate::responders::completion::{ResultRefused, complete_attempt};
use crate::responders::result::ReportedResult;
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::{
    A_QUARTER_SECOND, BroadcastFixture, CallFixture, CallSettings, UNTOUCHED_BRANCH,
    a_quarter_second_after, at_least_once, authz_defaults, calling_client, cel_compiler,
    jittered_fully, retrying,
};

const LONG_CALL: CallSettings = CallSettings {
    timeout: Duration::from_secs(120),
    stop_grace: None,
    result_retention: Duration::from_secs(3600),
};

const ATTEMPT_TIMEOUT_MS: u64 = 20_000;
const PAST_THE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(21);

fn times_out_after_twenty_seconds(policy: &mut PolicySnapshot) {
    policy.attempt_timeout_ms = Some(ATTEMPT_TIMEOUT_MS);
}

fn retries_the_timeout(policy: &mut PolicySnapshot) {
    times_out_after_twenty_seconds(policy);
    at_least_once(0)(policy);
    retrying(3, &[RetryOn::AttemptTimeout])(policy);
}

fn timed_out() -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        detail_code: "ATTEMPT_TIMEOUT".to_owned(),
        ..Outcome::default()
    }
}

fn timeout_of(fixture: &CallFixture, next: Next) -> FakeCall {
    FakeCall::Resolve(Resolve {
        reason: ResolveReason::AttemptTimedOut,
        target: ResolveTarget::Attempt(fixture.attempt.clone()),
        next,
    })
}

fn timeout_entry(fixture: &CallFixture) -> ExpiryId {
    fixture
        .attempt_entry(ExpiryKind::AttemptTimeout)
        .expect("a claimed attempt of a call with an attempt timeout has an entry")
        .0
}

fn retry_entry(fixture: &CallFixture) -> Option<(ExpiryId, Ts)> {
    fixture.backend.expiry_entry(
        ExpiryKind::RetryDue,
        &ExpirySubject::Branch {
            call_id: fixture.call_id,
            branch: Branch::Unicast,
        },
    )
}

#[tokio::test]
async fn a_timed_out_attempt_the_policy_retries_stops_and_its_call_waits_for_the_next_attempt() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_timeout).await;
    let entry = timeout_entry(&fixture);
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    let now = fixture.clock.now();
    let retry_at = Ts::try_from(now.unix_micros() + 1_000_000).expect("the test instant is valid");

    let ended = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt timed out");

    assert_eq!(ended, TimedOutAttempt::StoppedForRetry);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&timeout_of(&fixture, Next::StopAndRetryAt(retry_at)))
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff)
    );
    let attempt = fixture
        .backend
        .attempt_of(&fixture.call_id)
        .expect("the call has a claimed attempt");
    assert_eq!(attempt.ended_at, None, "the handler may still be running");
    assert_eq!(
        attempt.stopping.map(|stopping| stopping.reason),
        Some("ATTEMPT_TIMEOUT".to_owned())
    );
    assert_eq!(
        retry_entry(&fixture).map(|(_, due_at)| due_at),
        Some(retry_at)
    );
    assert_eq!(fixture.attempt_entry(ExpiryKind::AttemptTimeout), None);
    assert!(
        fixture
            .backend
            .published()
            .iter()
            .any(|(channel, event)| matches!(channel, Channel::Node(_))
                && matches!(event, Event::CancelAttempt { reason, .. } if reason == "ATTEMPT_TIMEOUT")),
        "the responder is told to stop"
    );
}

#[tokio::test]
async fn a_timed_out_attempt_is_retried_at_the_time_the_injected_draw_gives() {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        retries_the_timeout(policy);
        jittered_fully(policy);
    })
    .await;
    let entry = timeout_entry(&fixture);
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    let retry_at = a_quarter_second_after(fixture.clock.now());

    let ended = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &A_QUARTER_SECOND,
    )
    .await
    .expect("the attempt timed out");

    assert_eq!(ended, TimedOutAttempt::StoppedForRetry);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&timeout_of(&fixture, Next::StopAndRetryAt(retry_at)))
    );
}

#[tokio::test]
async fn a_timed_out_attempt_the_policy_does_not_retry_stops_with_the_timeout_pending() {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        times_out_after_twenty_seconds(policy);
        at_least_once(0)(policy);
    })
    .await;
    let entry = timeout_entry(&fixture);
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");

    let ended = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt timed out");

    assert_eq!(ended, TimedOutAttempt::Stopped);
    assert!(fixture.backend.take_calls().contains(&timeout_of(
        &fixture,
        Next::Stop {
            pending_outcome: timed_out()
        }
    )));
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running),
        "the call waits for the handler to stop"
    );
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(Outcome {
            executed: Executed::Unknown.into(),
            attempts: 1,
            call_id: fixture.call_id.to_string(),
            ..timed_out()
        })
    );
    assert_eq!(retry_entry(&fixture), None);
}

#[tokio::test]
async fn a_timed_out_attempt_of_an_at_most_once_call_is_never_retried_even_when_the_policy_lists_it()
 {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        times_out_after_twenty_seconds(policy);
        retrying(3, &[RetryOn::AttemptTimeout])(policy);
    })
    .await;
    let entry = timeout_entry(&fixture);
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");

    let ended = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt timed out");

    assert_eq!(ended, TimedOutAttempt::Stopped);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running)
    );
    assert_eq!(retry_entry(&fixture), None);
}

#[tokio::test]
async fn the_timeout_of_an_attempt_that_already_ended_acknowledges_its_entry() {
    let fixture = CallFixture::running_with(LONG_CALL, times_out_after_twenty_seconds).await;
    let entry = timeout_entry(&fixture);
    fixture
        .backend
        .complete(
            &fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"in time"),
            },
            Next::Final,
        )
        .await
        .expect("the handler answers in time");
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    let completed = fixture.backend.outcome_of(&fixture.call_id);
    fixture.backend.take_calls();

    let ended = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("there is no attempt left to stop");

    assert_eq!(ended, TimedOutAttempt::Stale);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&FakeCall::AckExpired {
                kind: ExpiryKind::AttemptTimeout,
                ids: vec![entry],
            })
    );
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), completed);
}

#[tokio::test]
async fn the_timeout_of_an_attempt_whose_call_is_gone_acknowledges_its_entry_and_resolves_nothing()
{
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_timeout).await;
    let entry = timeout_entry(&fixture);
    fixture.backend.lose_record(fixture.call_id);
    let claim = fixture.backend.claimed_by_a_reaper(
        ExpiryKind::AttemptTimeout,
        &ExpirySubject::Attempt(fixture.attempt.clone()),
    );
    fixture.backend.take_calls();

    let ended = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &claim,
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("a call that is gone has no attempt to stop");

    assert_eq!(ended, TimedOutAttempt::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::AttemptTimeout,
                ids: vec![entry],
            },
        ]
    );
    assert_eq!(fixture.attempt_entry(ExpiryKind::AttemptTimeout), None);
}

#[tokio::test]
async fn a_timeout_whose_call_cannot_be_read_is_reported_and_keeps_its_entry() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_timeout).await;
    let entry = timeout_entry(&fixture);
    fixture.backend.fail(FailingMethod::Call, 1);
    fixture.backend.take_calls();

    let failed = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Call {
            call_id: fixture.call_id
        }]
    );
    assert!(fixture.attempt_entry(ExpiryKind::AttemptTimeout).is_some());
}

#[tokio::test]
async fn a_timeout_entry_the_backend_would_not_acknowledge_is_reported() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_timeout).await;
    let entry = timeout_entry(&fixture);
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    fixture.backend.script_resolves([TransitionReply::Stale]);
    fixture.backend.fail(FailingMethod::AckExpired, 1);

    let failed = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(fixture.attempt_entry(ExpiryKind::AttemptTimeout).is_some());
}

#[tokio::test]
async fn a_timeout_the_backend_did_not_take_is_reported_and_keeps_its_entry() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_timeout).await;
    let entry = timeout_entry(&fixture);
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let failed = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(fixture.attempt_entry(ExpiryKind::AttemptTimeout).is_some());
}

fn retries_the_timeout_and_a_failure(policy: &mut PolicySnapshot) {
    times_out_after_twenty_seconds(policy);
    at_least_once(0)(policy);
    retrying(3, &[RetryOn::AttemptTimeout, RetryOn::ResponderFailed])(policy);
}

/// A call whose first attempt timed out and was stopped for a retry that waits in backoff: the attempt is
/// stopping, live and no longer the current one.
async fn stopped_for_a_retry() -> CallFixture {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_timeout_and_a_failure).await;
    let entry = timeout_entry(&fixture);
    fixture
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    let stopped = stop_timed_out_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt timed out");
    assert_eq!(stopped, TimedOutAttempt::StoppedForRetry);
    fixture.backend.take_calls();
    fixture
}

async fn report(fixture: &CallFixture, reported: ReportedResult) -> Result<(), ResultRefused> {
    complete_attempt(
        &fixture.backend,
        &fixture.latest,
        &fixture.session,
        &fixture.attempt,
        reported,
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await
}

fn completed_with(fixture: &CallFixture, next: &Next) -> bool {
    fixture.backend.take_calls().iter().any(|call| {
        matches!(
            call,
            FakeCall::Complete { attempt, next: sent, .. }
                if *attempt == fixture.attempt && sent == next
        )
    })
}

fn cancel_reason() -> CancelReason {
    CancelReason::try_from("the caller went away").expect("the test reason is short enough")
}

async fn cancel_as(fixture: &CallFixture, party: &Caller) -> Result<CancelResult, CallRefused> {
    let cel = cel_compiler();
    let defaults = authz_defaults();
    Cancellations::new(
        &fixture.backend,
        &*fixture.clock,
        CallAuthz::new(&fixture.latest, &cel, &defaults),
    )
    .cancel(party, fixture.call_id, &cancel_reason())
    .await
}

fn ended_with(
    fixture: &CallFixture,
    code: OutcomeCode,
    executed: Executed,
    detail: &str,
    detail_code: &str,
) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        detail: detail.to_owned(),
        detail_code: detail_code.to_owned(),
        attempts: 1,
        call_id: fixture.call_id.to_string(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn a_stopping_attempt_that_answers_ok_before_its_retry_is_dispatched_wins_the_call_and_supersedes_the_retry()
 {
    let fixture = stopped_for_a_retry().await;
    assert!(retry_entry(&fixture).is_some());

    report(&fixture, ReportedResult::Response(Vec::new()))
        .await
        .expect("a stopping attempt may still answer");

    assert!(completed_with(&fixture, &Next::Final));
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(ended_with(&fixture, OutcomeCode::Ok, Executed::Yes, "", ""))
    );
    assert_eq!(retry_entry(&fixture), None, "the retry is superseded");
}

#[tokio::test]
async fn the_failure_of_a_stopping_attempt_that_is_no_longer_the_current_one_ends_only_itself() {
    let fixture = stopped_for_a_retry().await;

    report(
        &fixture,
        ReportedResult::Failure {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
        },
    )
    .await
    .expect("the failure is recorded");

    assert!(
        completed_with(&fixture, &Next::Final),
        "no retry although the policy lists the failure and attempts are left"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff),
        "the call goes on to the attempt it scheduled"
    );
    assert!(retry_entry(&fixture).is_some());
    assert_eq!(
        fixture
            .backend
            .attempt_of(&fixture.call_id)
            .and_then(|attempt| attempt.outcome)
            .map(|outcome| outcome.code()),
        Some(OutcomeCode::ResponderFailed)
    );
}

#[tokio::test]
async fn the_cancel_acknowledgement_of_a_stopping_attempt_that_is_no_longer_the_current_one_ends_only_itself()
 {
    let fixture = stopped_for_a_retry().await;

    report(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the acknowledgement is recorded");

    assert!(completed_with(&fixture, &Next::Final));
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff)
    );
    assert!(retry_entry(&fixture).is_some());
}

#[tokio::test]
async fn the_deadline_of_a_call_whose_stopping_attempt_waits_for_its_retry_leaves_the_call_pending_until_the_attempt_ends()
 {
    let fixture = stopped_for_a_retry().await;
    fixture
        .clock
        .advance(LONG_CALL.timeout)
        .expect("the test clock stays in range");

    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline is reached");

    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::Deadline,
                target: ResolveTarget::Call(fixture.call_id),
                next: Next::Final,
            }))
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running),
        "the handler of the stopping attempt may still be running"
    );
    assert_eq!(
        retry_entry(&fixture),
        None,
        "no attempt is dispatched any more"
    );
    report(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the acknowledgement is recorded");
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(ended_with(
            &fixture,
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            "",
            ""
        ))
    );
}

#[tokio::test]
async fn the_cancel_of_a_call_whose_stopping_attempt_waits_for_its_retry_leaves_the_call_pending_until_the_attempt_ends()
 {
    let fixture = stopped_for_a_retry().await;

    let cancelled = cancel_as(&fixture, &calling_client())
        .await
        .expect("the caller may cancel its call");

    assert!(
        matches!(cancelled, CancelResult::Stopping { .. }),
        "{cancelled:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running)
    );
    assert_eq!(
        retry_entry(&fixture),
        None,
        "no attempt is dispatched any more"
    );
    report(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the acknowledgement is recorded");
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(ended_with(
            &fixture,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            "",
            ""
        ))
    );
}

#[tokio::test]
async fn a_stopping_attempt_that_answers_ok_after_the_deadline_still_wins_the_call() {
    let fixture = stopped_for_a_retry().await;
    fixture
        .clock
        .advance(LONG_CALL.timeout)
        .expect("the test clock stays in range");
    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline is reached");

    report(&fixture, ReportedResult::Response(Vec::new()))
        .await
        .expect("a stopping attempt may still answer");

    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(ended_with(&fixture, OutcomeCode::Ok, Executed::Yes, "", ""))
    );
}

#[tokio::test]
async fn the_timeout_of_one_branch_attempt_stops_it_and_backs_that_branch_off_alone() {
    let fleet = BroadcastFixture::running(LONG_CALL, retries_the_timeout).await;
    fleet
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    let retry_at = Ts::try_from(fleet.clock.now().unix_micros() + 1_000_000)
        .expect("the test instant is valid");
    let attempt = fleet.attempt("eu", 1);
    let (entry, _) = fleet
        .entry_of(ExpiryKind::AttemptTimeout, &attempt)
        .expect("a claimed attempt has a timeout");

    let stopped = stop_timed_out_attempt(
        &fleet.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the timeout stops the attempt");

    assert_eq!(stopped, TimedOutAttempt::StoppedForRetry);
    assert!(
        fleet
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::AttemptTimedOut,
                target: ResolveTarget::Attempt(attempt.clone()),
                next: Next::StopAndRetryAt(retry_at),
            })),
        "the continuation names the branch"
    );
    let eu = fleet.branch("eu").await;
    assert_eq!(
        (eu.state, eu.current_attempt.get(), eu.retries),
        (CallState::Backoff, 2, 1)
    );
    assert_eq!(
        eu.attempts
            .iter()
            .map(|made| (
                made.ended_at,
                made.stopping
                    .as_ref()
                    .map(|stopping| stopping.reason.clone())
            ))
            .collect::<Vec<_>>(),
        vec![(None, Some("ATTEMPT_TIMEOUT".to_owned()))],
        "the attempt stays live while it stops"
    );
    assert_eq!(fleet.standing("us").await, UNTOUCHED_BRANCH);
}

#[tokio::test]
async fn the_timeout_of_one_branch_attempt_that_nothing_retries_leaves_the_timeout_pending_on_that_branch()
 {
    let fleet = BroadcastFixture::running(LONG_CALL, times_out_after_twenty_seconds).await;
    fleet
        .clock
        .advance(PAST_THE_ATTEMPT_TIMEOUT)
        .expect("the test clock stays in range");
    let attempt = fleet.attempt("us", 1);
    let (entry, _) = fleet
        .entry_of(ExpiryKind::AttemptTimeout, &attempt)
        .expect("a claimed attempt has a timeout");

    let stopped = stop_timed_out_attempt(
        &fleet.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the timeout stops the attempt");

    assert_eq!(stopped, TimedOutAttempt::Stopped);
    assert!(
        fleet
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::AttemptTimedOut,
                target: ResolveTarget::Attempt(attempt.clone()),
                next: Next::Stop {
                    pending_outcome: timed_out(),
                },
            }))
    );
    let us = fleet.branch("us").await;
    assert_eq!(
        us.pending_outcome
            .map(|pending| (pending.code, pending.detail_code)),
        Some((
            i32::from(OutcomeCode::DeadlineExceeded),
            "ATTEMPT_TIMEOUT".to_owned()
        ))
    );
    assert_eq!(us.state, CallState::Running);
    assert_eq!(fleet.standing("eu").await, UNTOUCHED_BRANCH);
}
