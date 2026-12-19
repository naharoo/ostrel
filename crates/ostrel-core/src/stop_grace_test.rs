use std::time::Duration;

use ostrel_backend::types::{
    AttemptResult, CallState, CancelReason, CancelResult, ExpiryKind, Next, Resolve, ResolveReason,
    ResolveTarget,
};
use ostrel_backend::{BackendError, Clock as _};
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::admission::caller::Caller;
use crate::attachments::CallRefused;
use crate::call_authz::CallAuthz;
use crate::call_deadline::reach_deadline;
use crate::cancellation::Cancellations;
use crate::test_backend::{FakeCall, TransitionReply};
use crate::test_support::{
    CallFixture, CallSettings, authz_defaults, calling_client, cel_compiler,
};

const WENT_AWAY: &str = "the caller went away";
const STOP_GRACE: Duration = Duration::from_secs(5);
const PAST_THE_DEADLINE: Duration = Duration::from_secs(31);

/// Cancels the fixture's call as `party`, with the cluster's own rules.
async fn cancel_as(fixture: &CallFixture, party: &Caller) -> Result<CancelResult, CallRefused> {
    let cel = cel_compiler();
    let defaults = authz_defaults();
    Cancellations::new(
        &fixture.backend,
        &*fixture.clock,
        CallAuthz::new(&fixture.latest, &cel, &defaults),
    )
    .cancel(party, fixture.call_id, &reason())
    .await
}

fn reason() -> CancelReason {
    CancelReason::try_from(WENT_AWAY).expect("the test reason is short enough")
}

fn bounded() -> CallSettings {
    CallSettings {
        stop_grace: Some(STOP_GRACE),
        ..CallSettings::default()
    }
}

fn cancelled(executed: Executed) -> Outcome {
    Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: executed.into(),
        ..Outcome::default()
    }
}

/// A running call whose cancel its handler ignores, bounded by `settings`.
async fn ignoring_the_cancel(settings: CallSettings) -> CallFixture {
    let fixture = CallFixture::running(settings).await;
    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");
    fixture.backend.take_calls();
    fixture
}

#[tokio::test]
async fn a_call_admitted_without_a_stop_grace_bounds_no_stopping_attempt() {
    let fixture = ignoring_the_cancel(CallSettings::default()).await;

    assert_eq!(
        fixture.attempt_entry(ExpiryKind::StopGrace),
        None,
        "without a stop grace a stopping attempt runs until the handler ends"
    );
}

#[tokio::test]
async fn an_ignored_cancel_holds_the_call_until_the_handler_ends() {
    let fixture = ignoring_the_cancel(CallSettings::default()).await;
    let (entry, _) = fixture
        .call_entry(ExpiryKind::CallDeadline)
        .expect("the call has a deadline entry to name");
    fixture
        .clock
        .advance(Duration::from_secs(600))
        .expect("the test clock stays in range");

    let ended = give_up_stopping(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
    )
    .await
    .expect("there is no grace to give up on");

    assert_eq!(ended, StopGraceEnded::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running),
        "the call holds its record and its slots while the handler runs on"
    );

    fixture
        .backend
        .complete(&fixture.attempt, AttemptResult::Cancelled, Next::Final)
        .await
        .expect("the handler finally stops");

    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(Outcome {
            attempts: 1,
            call_id: fixture.call_id.to_string(),
            ..cancelled(Executed::Unknown)
        }),
        "the outcome decided when the cancel arrived becomes the final one"
    );
}

#[tokio::test]
async fn a_cancel_bounds_a_stopping_attempt_by_the_calls_own_stop_grace() {
    let fixture = CallFixture::running(bounded()).await;
    let cancelled_at = fixture.clock.now();

    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");

    let (_, due) = fixture
        .attempt_entry(ExpiryKind::StopGrace)
        .expect("a bounded stopping attempt has a stop grace entry");
    assert_eq!(
        due,
        Ts::try_from(cancelled_at.unix_micros() + 5_000_000).expect("the grace stays in range")
    );
}

#[tokio::test]
async fn the_deadline_bounds_a_stopping_attempt_by_the_calls_own_stop_grace() {
    let fixture = CallFixture::running(bounded()).await;
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");

    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline stops the attempt");

    let (_, due) = fixture
        .attempt_entry(ExpiryKind::StopGrace)
        .expect("a bounded stopping attempt has a stop grace entry");
    assert_eq!(
        due,
        Ts::try_from(fixture.clock.now().unix_micros() + 5_000_000)
            .expect("the grace stays in range")
    );
}

#[tokio::test]
async fn a_stopping_attempt_before_its_stop_grace_keeps_running() {
    let fixture = ignoring_the_cancel(bounded()).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::StopGrace)
        .expect("a bounded stopping attempt has a stop grace entry");
    fixture
        .clock
        .advance(Duration::from_secs(4))
        .expect("the test clock stays in range");

    let ended = give_up_stopping(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
    )
    .await
    .expect("the grace has not run out");

    assert_eq!(ended, StopGraceEnded::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running)
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Resolve(Resolve {
                reason: ResolveReason::StopGraceExpired,
                target: ResolveTarget::Attempt(fixture.attempt.clone()),
                next: Next::Final,
            }),
            FakeCall::AckExpired {
                kind: ExpiryKind::StopGrace,
                ids: vec![entry],
            },
        ]
    );
}

#[tokio::test]
async fn a_stopping_attempt_past_its_stop_grace_is_given_up_and_its_call_completes() {
    let fixture = ignoring_the_cancel(bounded()).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::StopGrace)
        .expect("a bounded stopping attempt has a stop grace entry");
    fixture
        .clock
        .advance(STOP_GRACE)
        .expect("the test clock stays in range");

    let ended = give_up_stopping(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
    )
    .await
    .expect("the grace ran out");

    assert_eq!(ended, StopGraceEnded::GaveUp);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed),
        "the call has no live attempt left"
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(Outcome {
            attempts: 1,
            call_id: fixture.call_id.to_string(),
            ..cancelled(Executed::Unknown)
        })
    );
    let attempt = fixture
        .backend
        .attempt_of(&fixture.call_id)
        .expect("the call has a claimed attempt");
    assert_eq!(attempt.outcome, Some(cancelled(Executed::Unknown)));
    assert_eq!(attempt.ended_at, Some(fixture.clock.now()));
    assert_eq!(
        fixture.attempt_entry(ExpiryKind::StopGrace),
        None,
        "an attempt that ended keeps no entry"
    );
}

#[tokio::test]
async fn the_stop_grace_of_an_attempt_that_already_ended_acknowledges_its_entry() {
    let fixture = ignoring_the_cancel(bounded()).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::StopGrace)
        .expect("a bounded stopping attempt has a stop grace entry");
    fixture
        .backend
        .complete(&fixture.attempt, AttemptResult::Cancelled, Next::Final)
        .await
        .expect("the handler stops before the grace runs out");
    fixture
        .clock
        .advance(STOP_GRACE)
        .expect("the test clock stays in range");
    let completed = fixture.backend.outcome_of(&fixture.call_id);
    fixture.backend.take_calls();

    let ended = give_up_stopping(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
    )
    .await
    .expect("there is no attempt left to give up on");

    assert_eq!(ended, StopGraceEnded::Stale);
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), completed);
}

#[tokio::test]
async fn a_stop_grace_the_backend_did_not_take_is_reported() {
    let fixture = ignoring_the_cancel(bounded()).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::StopGrace)
        .expect("a bounded stopping attempt has a stop grace entry");
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let failed = give_up_stopping(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(
        fixture.attempt_entry(ExpiryKind::StopGrace).is_some(),
        "the attempt keeps its stop grace entry for the next reaper"
    );
}
