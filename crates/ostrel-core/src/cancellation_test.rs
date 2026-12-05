use std::time::Duration;

use ostrel_backend::types::{
    AttemptProgress, AttemptRecord, AttemptState, CallSelector, CallState, CancelReason,
    CancelRequest, Channel, Event,
};
use ostrel_backend::{BackendError, Clock as _};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;
use ostrel_config::{AuthzDefaults, CelExpression};

use super::*;
use crate::admission::caller::Caller;
use crate::attachments::CallRefused;
use crate::call_authz::CallAuthz;
use crate::call_deadline::reach_deadline;
use crate::test_backend::{FailingMethod, FakeCall};
use crate::test_support::{
    CALLING_CLIENT, CallFixture, CallSettings, authz_defaults, caller, calling_client,
    cel_compiler, config,
};

const WENT_AWAY: &str = "the caller went away";
/// The stop reason a call's own deadline gives the attempt it stops.
const DEADLINE: &str = "DEADLINE";
const PAST_THE_DEADLINE: Duration = Duration::from_secs(31);

/// The node's cancel use case, with the rules it applies.
fn cancellations<'a>(
    fixture: &'a CallFixture,
    cel: &'a CelCompiler,
    defaults: &'a AuthzDefaultRules,
) -> Cancellations<'a> {
    Cancellations::new(
        &fixture.backend,
        CallAuthz::new(&fixture.latest, cel, defaults),
    )
}

/// Cancels the fixture's call as `party`, with the cluster's own rules.
async fn cancel_as(fixture: &CallFixture, party: &Caller) -> Result<CancelResult, CallRefused> {
    let cel = cel_compiler();
    let defaults = authz_defaults();
    cancellations(fixture, &cel, &defaults)
        .cancel(party, fixture.call_id, &reason())
        .await
}

fn reason() -> CancelReason {
    CancelReason::try_from(WENT_AWAY).expect("the test reason is short enough")
}

fn requested(call_id: CallId) -> FakeCall {
    FakeCall::Cancel {
        selector: CallSelector::CallId(call_id),
        request: CancelRequest {
            reason: WENT_AWAY.to_owned(),
            by: CALLING_CLIENT.to_owned(),
        },
    }
}

fn cancelled(call_id: CallId, executed: Executed, attempts: u32) -> Outcome {
    Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: executed.into(),
        attempts,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

/// The cancels the Backend sent to the nodes of stopping attempts, in order.
fn cancels_sent(fixture: &CallFixture) -> Vec<(Channel, Event)> {
    fixture
        .backend
        .published()
        .into_iter()
        .filter(|(_, event)| matches!(event, Event::CancelAttempt { .. }))
        .collect()
}

/// The record of the attempt a responder claimed of the call.
fn attempt_of(fixture: &CallFixture) -> AttemptRecord {
    fixture
        .backend
        .attempt_of(&fixture.call_id)
        .expect("the call has a claimed attempt")
}

/// Why the call's claimed attempt is stopping, if anything asked it to.
fn stop_reason_of(fixture: &CallFixture) -> Option<String> {
    attempt_of(fixture).stopping.map(|stopping| stopping.reason)
}

#[tokio::test]
async fn cancelling_before_any_claim_completes_the_call_without_executing() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;

    let result = cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel ends the call");

    assert!(
        matches!(result, CancelResult::Finished { call_id: b_call_id, outcome: b_outcome, .. } if b_call_id == fixture.call_id && b_outcome == cancelled(fixture.call_id, Executed::No, 0)),
        "nothing ran and nothing will, so the call is guaranteed not to have executed"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            requested(fixture.call_id),
        ],
        "the call is read to apply the rule, then cancelled"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
}

#[tokio::test]
async fn cancelling_a_queued_call_takes_its_invocation_out_of_the_queue() {
    let fixture = CallFixture::queued(CallSettings::default()).await;

    let result = cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel ends the call");

    assert!(
        matches!(result, CancelResult::Finished { call_id: b_call_id, outcome: b_outcome, .. } if b_call_id == fixture.call_id && b_outcome == cancelled(fixture.call_id, Executed::No, 1))
    );
    assert_eq!(
        fixture.attempt_entry(ostrel_backend::types::ExpiryKind::Queue),
        None,
        "no responder can claim the invocation any more"
    );
}

#[tokio::test]
async fn cancelling_a_running_attempt_stops_it_and_leaves_the_call_running() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    let result = cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");

    assert!(
        matches!(result, CancelResult::Stopping { call_id: b_call_id, .. } if b_call_id == fixture.call_id)
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running)
    );
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(cancelled(fixture.call_id, Executed::Unknown, 1)),
        "the handler may have run, so whether the call executed is unknown"
    );
    assert_eq!(stop_reason_of(&fixture), Some(WENT_AWAY.to_owned()));
}

#[tokio::test]
async fn cancelling_a_running_attempt_names_who_asked_and_why_on_the_record() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");

    let record = fixture.record().await;
    let mark = record.cancel.expect("the record carries the cancel");
    assert_eq!(mark.reason, WENT_AWAY);
    assert_eq!(mark.by, CALLING_CLIENT);
    assert_eq!(mark.requested_at, fixture.clock.now());
}

#[tokio::test]
async fn cancelling_a_running_attempt_sends_its_responder_the_callers_reason() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");

    assert_eq!(
        cancels_sent(&fixture).first(),
        Some(&(
            Channel::Node(fixture.node_id),
            Event::CancelAttempt {
                attempt: fixture.attempt.clone(),
                reason: WENT_AWAY.to_owned(),
            }
        )),
        "the fast path reaches the node holding the attempt's Session"
    );
}

#[tokio::test]
async fn a_heartbeat_of_a_stopping_attempt_is_answered_with_the_cancel() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");

    let states = fixture
        .backend
        .progress(&[AttemptProgress {
            attempt_ref: fixture.attempt.clone(),
            session_id: fixture.session.clone(),
            node_id: fixture.node_id,
            lease_ttl: Duration::from_secs(30),
            progress: None,
        }])
        .await
        .expect("the heartbeat is answered");

    assert_eq!(
        states,
        vec![AttemptState::CancelRequested {
            reason: WENT_AWAY.to_owned()
        }],
        "the guaranteed path reaches a responder that moved to another node"
    );
}

#[tokio::test]
async fn cancelling_a_call_that_already_finished_changes_nothing() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let finished = cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel ends the call");
    fixture.backend.take_calls();

    let again = cancel_as(&fixture, &calling_client())
        .await
        .expect("cancelling a terminal call is a no-op");

    assert!(
        matches!(
            (&again, &finished),
            (
                CancelResult::Finished { call_id: again_call, outcome: again_outcome, moved: replay },
                CancelResult::Finished { call_id: first_call, outcome: first_outcome, .. },
            ) if again_call == first_call
                && again_outcome == first_outcome
                && replay.made == Made::Replay
        ),
        "a second cancel reports the outcome the call already has, as a replay: {again:?}"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            requested(fixture.call_id),
        ],
        "nothing but the read the rule needs and the cancel itself reached the Backend"
    );
}

#[tokio::test]
async fn cancelling_a_running_call_again_changes_nothing() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");
    let stopping = attempt_of(&fixture).stopping;

    let cel = cel_compiler();
    let defaults = authz_defaults();
    let again = cancellations(&fixture, &cel, &defaults)
        .cancel(
            &calling_client(),
            fixture.call_id,
            &CancelReason::try_from("again").expect("the test reason is short enough"),
        )
        .await
        .expect("the call is already stopping");

    assert!(
        matches!(again, CancelResult::Stopping { call_id: b_call_id, .. } if b_call_id == fixture.call_id)
    );
    assert_eq!(
        attempt_of(&fixture).stopping,
        stopping,
        "the attempt keeps the reason and the instant of the cancel that stopped it"
    );
}

#[tokio::test]
async fn cancelling_a_call_no_backend_holds_a_record_of_is_not_found() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let gone = CallId::generate();

    let cel = cel_compiler();
    let defaults = authz_defaults();
    let result = cancellations(&fixture, &cel, &defaults)
        .cancel(&calling_client(), gone, &reason())
        .await
        .expect("there is nothing to cancel");

    assert_eq!(result, CancelResult::NotFound);
}

#[tokio::test]
async fn a_cancel_after_the_deadline_keeps_the_deadlines_outcome_and_forwards_its_reason() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");
    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline stops the attempt");
    let pending = fixture.backend.pending_outcome_of(&fixture.call_id);

    cancel_as(&fixture, &calling_client())
        .await
        .expect("the call is already stopping");

    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        pending,
        "the first outcome decided for the call wins"
    );
    assert_eq!(
        stop_reason_of(&fixture),
        Some(WENT_AWAY.to_owned()),
        "the later stop reason still reaches the attempt"
    );
    assert_eq!(
        cancels_sent(&fixture).last(),
        Some(&(
            Channel::Node(fixture.node_id),
            Event::CancelAttempt {
                attempt: fixture.attempt.clone(),
                reason: WENT_AWAY.to_owned(),
            }
        )),
        "the cancel the attempt is sent last names the reason of the later stop"
    );
}

#[tokio::test]
async fn the_deadline_after_a_cancel_keeps_the_cancels_outcome_and_forwards_its_reason() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");

    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline reaches the stopping attempt");

    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(cancelled(fixture.call_id, Executed::Unknown, 1)),
        "the first outcome decided for the call wins"
    );
    assert_eq!(
        stop_reason_of(&fixture),
        Some(DEADLINE.to_owned()),
        "the later stop reason still reaches the attempt"
    );
}

#[tokio::test]
async fn a_cancel_the_backend_did_not_take_is_reported() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture.backend.fail(FailingMethod::Cancel, 1);

    let failed = cancel_as(&fixture, &calling_client()).await;

    assert!(
        matches!(
            failed,
            Err(CallRefused::Backend(BackendError::NotExecuted { .. }))
        ),
        "{failed:?}"
    );
    assert_eq!(
        stop_reason_of(&fixture),
        None,
        "nothing stopped the attempt"
    );
}

#[tokio::test]
async fn cancelling_a_call_the_rules_refuse_is_the_answer_an_unknown_call_gets() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    let refused = cancel_as(&fixture, &caller("billing-app", ""))
        .await
        .expect("a party the rules refuse cancels nothing");

    assert_eq!(
        refused,
        CancelResult::NotFound,
        "a refusal is the same answer a call that does not exist gets"
    );
    assert_eq!(
        stop_reason_of(&fixture),
        None,
        "the call the party may not cancel is untouched"
    );
    assert_eq!(fixture.backend.pending_outcome_of(&fixture.call_id), None);
}

#[tokio::test]
async fn an_anonymous_party_may_not_cancel_a_call() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    let refused = cancel_as(&fixture, &caller("", ""))
        .await
        .expect("an anonymous party cancels nothing");

    assert_eq!(refused, CancelResult::NotFound);
    assert_eq!(stop_reason_of(&fixture), None);
}

#[tokio::test]
async fn a_cluster_that_denies_every_cancel_leaves_the_call_running() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let cel = cel_compiler();
    let defaults = AuthzDefaultRules::compile(
        &cel,
        &AuthzDefaults {
            default_cancel: CelExpression::new("false"),
            ..config().auth.authz
        },
    )
    .expect("the test cancel default compiles");

    let refused = cancellations(&fixture, &cel, &defaults)
        .cancel(&calling_client(), fixture.call_id, &reason())
        .await
        .expect("nobody cancels under this configuration");

    assert_eq!(refused, CancelResult::NotFound);
    assert_eq!(stop_reason_of(&fixture), None);
}

#[tokio::test]
async fn the_cancel_the_record_keeps_names_the_party_that_asked() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    cancel_as(&fixture, &calling_client())
        .await
        .expect("the cancel stops the attempt");

    let record = fixture.record().await;
    let mark = record.cancel.expect("the record carries the cancel");
    assert_eq!(
        mark.by, CALLING_CLIENT,
        "the principal on the record is the one the node authenticated, not one the edge supplied"
    );
}
