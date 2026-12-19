use std::time::Duration;

use crate::dispatch::retry_timers::RetryTimers;
use bytes::Bytes;
use ostrel_backend::types::{
    AttemptProgress, AttemptResult, CallState, Channel, ClaimId, Event, ExpiryId, ExpiryKind,
    ExpirySubject, Next, Resolve, ResolveReason, ResolveTarget,
};
use ostrel_backend::{BackendError, Clock as _};
use ostrel_gateway_proto::identifiers::Branch;
use ostrel_gateway_proto::ostrel::RetryOn;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode, Progress};
use ostrel_proto::ostrel::internal::v1::PolicySnapshot;
use ostrel_values::Ts;

use super::*;
use crate::payload_seal::PayloadSeal;
use crate::responders::completion::complete_attempt;
use crate::responders::result::ReportedResult;
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::reported;
use crate::test_support::{
    A_QUARTER_SECOND, BroadcastFixture, CallFixture, CallSettings, UNTOUCHED_BRANCH,
    a_quarter_second_after, at_least_once, jittered_fully, retrying,
};

const LONG_CALL: CallSettings = CallSettings {
    timeout: Duration::from_secs(120),
    stop_grace: None,
    result_retention: Duration::from_secs(3600),
};

const PROGRESS_INTERVAL: Duration = Duration::from_secs(10);
const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const JUST_UNDER_THE_INTERVAL: Duration = Duration::from_micros(9_999_999);
const ONE_SECOND_UNDER_THE_INTERVAL: Duration = Duration::from_secs(9);

fn asks_for_progress_every_ten_seconds(policy: &mut PolicySnapshot) {
    policy.progress_interval_ms = Some(10_000);
}

fn retries_the_silence(policy: &mut PolicySnapshot) {
    asks_for_progress_every_ten_seconds(policy);
    at_least_once(0)(policy);
    retrying(3, &[RetryOn::ResponderFailed])(policy);
}

fn silent() -> Outcome {
    Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        detail_code: "PROGRESS_TIMEOUT".to_owned(),
        ..Outcome::default()
    }
}

fn missed_by(fixture: &CallFixture, next: Next) -> FakeCall {
    FakeCall::Resolve(Resolve {
        reason: ResolveReason::ProgressMissed,
        target: ResolveTarget::Attempt(fixture.attempt.clone()),
        next,
    })
}

fn progress_entry(fixture: &CallFixture) -> ExpiryId {
    fixture
        .attempt_entry(ExpiryKind::Progress)
        .expect("a claimed attempt of a call that asks for progress has an entry")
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

fn past_the_interval(fixture: &CallFixture) {
    fixture
        .clock
        .advance(PROGRESS_INTERVAL)
        .expect("the test clock stays in range");
}

fn heartbeat(fixture: &CallFixture, progress: Option<Progress>) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: fixture.attempt.clone(),
        session_id: fixture.session.clone(),
        node_id: fixture.node_id,
        lease_ttl: Duration::from_secs(30),
        progress: progress.map(reported),
    }
}

#[tokio::test]
async fn an_attempt_that_reported_no_progress_the_policy_retries_stops_and_its_call_waits_for_the_next_attempt()
 {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);
    let retry_at = Ts::try_from(fixture.clock.now().unix_micros() + 1_000_000)
        .expect("the test instant is valid");

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");

    assert_eq!(ended, SilentAttempt::StoppedForRetry);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&missed_by(&fixture, Next::StopAndRetryAt(retry_at)))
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
        Some("PROGRESS_TIMEOUT".to_owned())
    );
    assert_eq!(
        retry_entry(&fixture).map(|(_, due_at)| due_at),
        Some(retry_at)
    );
    assert!(
        fixture
            .backend
            .published()
            .iter()
            .any(|(channel, event)| matches!(channel, Channel::Node(_))
                && matches!(event, Event::CancelAttempt { reason, .. } if reason == "PROGRESS_TIMEOUT")),
        "the responder is told to stop"
    );
}

#[tokio::test]
async fn a_silent_attempt_is_retried_at_the_time_the_injected_draw_gives() {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        retries_the_silence(policy);
        jittered_fully(policy);
    })
    .await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);
    let retry_at = a_quarter_second_after(fixture.clock.now());

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &A_QUARTER_SECOND,
    )
    .await
    .expect("the attempt was silent");

    assert_eq!(ended, SilentAttempt::StoppedForRetry);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&missed_by(&fixture, Next::StopAndRetryAt(retry_at)))
    );
}

#[tokio::test]
async fn an_attempt_that_reported_no_progress_the_policy_does_not_retry_stops_with_the_failure_pending()
 {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        asks_for_progress_every_ten_seconds(policy);
        at_least_once(0)(policy);
        retrying(3, &[RetryOn::AttemptTimeout])(policy);
    })
    .await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");

    assert_eq!(ended, SilentAttempt::Stopped);
    assert!(fixture.backend.take_calls().contains(&missed_by(
        &fixture,
        Next::Stop {
            pending_outcome: silent()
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
            ..silent()
        })
    );
    assert_eq!(retry_entry(&fixture), None);
}

#[tokio::test]
async fn an_attempt_of_an_at_most_once_call_that_reported_no_progress_is_never_retried_even_when_the_policy_lists_it()
 {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        asks_for_progress_every_ten_seconds(policy);
        retrying(3, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");

    assert_eq!(ended, SilentAttempt::Stopped);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running)
    );
    assert_eq!(retry_entry(&fixture), None);
}

#[tokio::test]
async fn the_last_attempt_the_policy_allows_that_reported_no_progress_is_not_retried() {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        asks_for_progress_every_ten_seconds(policy);
        at_least_once(0)(policy);
        retrying(1, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");

    assert_eq!(ended, SilentAttempt::Stopped);
    assert_eq!(retry_entry(&fixture), None);
}

#[tokio::test]
async fn a_heartbeat_is_not_progress_and_the_attempt_that_only_heartbeats_is_stopped() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    fixture
        .clock
        .advance(ONE_SECOND_UNDER_THE_INTERVAL)
        .expect("the test clock stays in range");
    fixture
        .backend
        .progress(&[heartbeat(&fixture, None)])
        .await
        .expect("the heartbeat is answered");
    fixture
        .clock
        .advance(Duration::from_secs(1))
        .expect("the test clock stays in range");

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");

    assert_eq!(ended, SilentAttempt::StoppedForRetry);
}

#[tokio::test]
async fn an_attempt_that_reported_progress_since_its_entry_was_claimed_is_not_stopped() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    fixture
        .clock
        .advance(Duration::from_secs(4))
        .expect("the test clock stays in range");
    fixture
        .backend
        .progress(&[heartbeat(&fixture, Some(Progress::default()))])
        .await
        .expect("the report is answered");
    fixture
        .clock
        .advance(Duration::from_secs(6))
        .expect("the test clock stays in range");
    fixture.backend.take_calls();

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the report outran the reaper");

    assert_eq!(ended, SilentAttempt::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running)
    );
    assert_eq!(fixture.backend.pending_outcome_of(&fixture.call_id), None);
    assert_eq!(
        fixture
            .backend
            .attempt_of(&fixture.call_id)
            .and_then(|attempt| attempt.stopping),
        None
    );
}

#[tokio::test]
async fn a_report_that_re_armed_the_entry_after_its_claim_leaves_the_entry_to_come_due_again() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    past_the_interval(&fixture);
    let claimed = fixture
        .backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Progress,
            10,
            Duration::from_secs(30),
        )
        .await
        .expect("the entry is claimed");
    let entry = claimed[0].id().clone();
    fixture
        .backend
        .progress(&[heartbeat(&fixture, Some(Progress::default()))])
        .await
        .expect("the report is answered");
    let reported_at = fixture.backend.expiry_entry(
        ExpiryKind::Progress,
        &ExpirySubject::Attempt(fixture.attempt.clone()),
    );

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the report outran the reaper");

    assert_eq!(ended, SilentAttempt::Stale);
    assert_eq!(
        fixture.backend.expiry_entry(
            ExpiryKind::Progress,
            &ExpirySubject::Attempt(fixture.attempt.clone())
        ),
        reported_at,
        "the entry the report moved is still there, due a progress interval after the report"
    );
    assert!(reported_at.is_some());
}

#[tokio::test]
async fn an_attempt_one_microsecond_before_its_progress_is_due_is_not_stopped_and_at_the_instant_it_is()
 {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    fixture
        .clock
        .advance(JUST_UNDER_THE_INTERVAL)
        .expect("the test clock stays in range");

    let early = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the entry is acknowledged");
    fixture
        .clock
        .advance(ONE_MICROSECOND)
        .expect("the test clock stays in range");
    let on_time = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");

    assert_eq!(early, SilentAttempt::Stale);
    assert_eq!(on_time, SilentAttempt::StoppedForRetry);
}

#[tokio::test]
async fn the_silence_of_an_attempt_that_already_ended_acknowledges_its_entry() {
    let fixture = CallFixture::running_with(LONG_CALL, asks_for_progress_every_ten_seconds).await;
    let entry = progress_entry(&fixture);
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
    past_the_interval(&fixture);
    let completed = fixture.backend.outcome_of(&fixture.call_id);
    fixture.backend.take_calls();

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("there is no attempt left to stop");

    assert_eq!(ended, SilentAttempt::Stale);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&FakeCall::AckExpired {
                kind: ExpiryKind::Progress,
                ids: vec![entry],
            })
    );
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), completed);
}

#[tokio::test]
async fn the_silence_of_an_attempt_whose_call_is_gone_acknowledges_its_entry_and_resolves_nothing()
{
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    fixture.backend.lose_record(fixture.call_id);
    fixture.backend.take_calls();

    let ended = stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("a call that is gone has no attempt to stop");

    assert_eq!(ended, SilentAttempt::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::Progress,
                ids: vec![entry],
            },
        ]
    );
}

#[tokio::test]
async fn a_silence_whose_call_cannot_be_read_is_reported_and_keeps_its_entry() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    fixture.backend.fail(FailingMethod::Call, 1);
    fixture.backend.take_calls();

    let failed = stop_silent_attempt(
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
    assert!(fixture.attempt_entry(ExpiryKind::Progress).is_some());
}

#[tokio::test]
async fn a_progress_entry_the_backend_would_not_acknowledge_is_reported() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);
    fixture.backend.script_resolves([TransitionReply::Stale]);
    fixture.backend.fail(FailingMethod::AckExpired, 1);

    let failed = stop_silent_attempt(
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
    assert!(fixture.attempt_entry(ExpiryKind::Progress).is_some());
}

#[tokio::test]
async fn a_stop_the_backend_did_not_take_is_reported_and_keeps_its_entry() {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let failed = stop_silent_attempt(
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
    assert!(fixture.attempt_entry(ExpiryKind::Progress).is_some());
}

#[tokio::test]
async fn a_stopping_attempt_that_answers_ok_after_its_silence_wins_the_call() {
    let fixture = CallFixture::running_with(LONG_CALL, |policy| {
        asks_for_progress_every_ten_seconds(policy);
        at_least_once(0)(policy);
    })
    .await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);
    stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");
    fixture.backend.take_calls();

    complete_attempt(
        &fixture.backend,
        &fixture.latest,
        &fixture.session,
        &fixture.attempt,
        ReportedResult::Response(Vec::new()),
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await
    .expect("a stopping attempt may still answer");

    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id).map(|outcome| (
            outcome.code,
            outcome.executed,
            outcome.detail_code
        )),
        Some((OutcomeCode::Ok.into(), Executed::Yes.into(), String::new()))
    );
}

#[tokio::test]
async fn a_stopping_attempt_that_answers_ok_before_its_retry_is_dispatched_wins_the_call_and_supersedes_the_retry()
 {
    let fixture = CallFixture::running_with(LONG_CALL, retries_the_silence).await;
    let entry = progress_entry(&fixture);
    past_the_interval(&fixture);
    stop_silent_attempt(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt was silent");
    assert!(retry_entry(&fixture).is_some());

    complete_attempt(
        &fixture.backend,
        &fixture.latest,
        &fixture.session,
        &fixture.attempt,
        ReportedResult::Response(Vec::new()),
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await
    .expect("a stopping attempt may still answer");

    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(retry_entry(&fixture), None, "the retry is superseded");
}

#[tokio::test]
async fn the_silence_of_one_branch_attempt_stops_it_and_backs_that_branch_off_alone() {
    let fleet = BroadcastFixture::running(LONG_CALL, retries_the_silence).await;
    fleet
        .clock
        .advance(PROGRESS_INTERVAL)
        .expect("the test clock stays in range");
    let retry_at = Ts::try_from(fleet.clock.now().unix_micros() + 1_000_000)
        .expect("the test instant is valid");
    let attempt = fleet.attempt("eu", 1);
    let (entry, _) = fleet
        .entry_of(ExpiryKind::Progress, &attempt)
        .expect("a claimed attempt of a call that asks for progress has an entry");

    let stopped = stop_silent_attempt(
        &fleet.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the silence stops the attempt");

    assert_eq!(stopped, SilentAttempt::StoppedForRetry);
    assert!(
        fleet
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::ProgressMissed,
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
            .map(|made| made
                .stopping
                .as_ref()
                .map(|stopping| stopping.reason.clone()))
            .collect::<Vec<_>>(),
        vec![Some("PROGRESS_TIMEOUT".to_owned())]
    );
    assert_eq!(fleet.standing("us").await, UNTOUCHED_BRANCH);
}

#[tokio::test]
async fn the_silence_of_one_branch_attempt_that_nothing_retries_leaves_it_pending_on_that_branch() {
    let fleet = BroadcastFixture::running(LONG_CALL, asks_for_progress_every_ten_seconds).await;
    fleet
        .clock
        .advance(PROGRESS_INTERVAL)
        .expect("the test clock stays in range");
    let attempt = fleet.attempt("us", 1);
    let (entry, _) = fleet
        .entry_of(ExpiryKind::Progress, &attempt)
        .expect("a claimed attempt of a call that asks for progress has an entry");

    let stopped = stop_silent_attempt(
        &fleet.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the silence stops the attempt");

    assert_eq!(stopped, SilentAttempt::Stopped);
    assert!(
        fleet
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::ProgressMissed,
                target: ResolveTarget::Attempt(attempt.clone()),
                next: Next::Stop {
                    pending_outcome: silent(),
                },
            }))
    );
    let us = fleet.branch("us").await;
    assert_eq!(
        us.pending_outcome
            .map(|pending| (pending.code, pending.detail_code)),
        Some((
            i32::from(OutcomeCode::ResponderFailed),
            "PROGRESS_TIMEOUT".to_owned()
        ))
    );
    assert_eq!(us.state, CallState::Running);
    assert_eq!(fleet.standing("eu").await, UNTOUCHED_BRANCH);
}
