use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    AttemptProgress, AttemptRecord, AttemptResult, AttemptState, CallSelector, CallState,
    CancelReason, CancelRequest, Channel, DedupSpec, Event, Made, NewCall, Next, SweepKind,
};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode, RejectReason};
use ostrel_values::Ts;
use prost_types::value::Kind;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;
use ostrel_config::{AuthzDefaults, CelExpression, ListenerKind};

use super::*;
use crate::admission::caller::Caller;
use crate::admission::idempotency_key::KeyError;
use crate::admission::rejection::Rejection;
use crate::attachments::CallRefused;
use crate::audit::{AuditClock, AuditLog};
use crate::call_authz::CallAuthz;
use crate::call_deadline::reach_deadline;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{
    CALL_TRACE_ID, CALLING_CLIENT, CALLING_SCOPE, CREATE, CallFixture, CallSettings,
    KEYED_CONTRACT, authz_defaults, backend_clock, caller, calling_client, cel_compiler, config,
    listener, new_call, op, orders_revision, synced_revisions,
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
        &*fixture.clock,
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
async fn a_cancel_the_node_makes_because_the_caller_left_is_not_judged_by_the_cancel_rule() {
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

    let stopped = cancellations(&fixture, &cel, &defaults)
        .cancel_unruled(fixture.call_id, "", &reason())
        .await
        .expect("the node stops the call whose caller left");

    assert!(
        matches!(stopped, CancelResult::Stopping { call_id, .. } if call_id == fixture.call_id),
        "the cancel rule of a cluster that denies every cancel does not apply to the node: {stopped:?}"
    );
    assert_eq!(stop_reason_of(&fixture), Some(WENT_AWAY.to_owned()));
}

/// The cancel rule of a cluster that denies every cancel.
fn no_cancels() -> (CelCompiler, AuthzDefaultRules) {
    let cel = cel_compiler();
    let defaults = AuthzDefaultRules::compile(
        &cel,
        &AuthzDefaults {
            default_cancel: CelExpression::new("false"),
            ..config().auth.authz
        },
    )
    .expect("the test cancel default compiles");
    (cel, defaults)
}

#[tokio::test]
async fn the_party_that_made_a_call_cancels_it_from_its_own_stream_where_the_cancel_rule_refuses_it()
 {
    let anonymous = caller("", "");
    let (cel, denying) = no_cancels();
    for (what, party, defaults) in [
        ("an anonymous party", anonymous, authz_defaults()),
        (
            "a party under a cluster that denies every cancel",
            calling_client(),
            denying,
        ),
    ] {
        let fixture = CallFixture::running(CallSettings::default()).await;

        let stopped = cancellations(&fixture, &cel, &defaults)
            .cancel_from_stream(
                &party,
                fixture.call_id,
                &reason(),
                CallRole::MadeTheCall,
                ListenerKind::Grpc,
            )
            .await
            .expect("the maker of a call cancels it");

        assert!(
            matches!(stopped, CancelResult::Stopping { call_id, .. } if call_id == fixture.call_id),
            "{what}: {stopped:?}"
        );
        assert_eq!(
            stop_reason_of(&fixture),
            Some(WENT_AWAY.to_owned()),
            "{what}"
        );
        let mark = fixture
            .record()
            .await
            .cancel
            .expect("the record keeps the cancel");
        assert_eq!(
            mark.by, party.client.id,
            "{what}: the record names the party that cancelled"
        );
    }
}

#[tokio::test]
async fn a_party_attached_to_a_call_is_judged_by_the_cancel_rule_when_it_cancels_from_its_stream() {
    for (what, party) in [
        ("an anonymous party", caller("", "")),
        ("a party the rule refuses", caller("billing-app", "")),
    ] {
        let fixture = CallFixture::running(CallSettings::default()).await;
        let cel = cel_compiler();
        let defaults = authz_defaults();

        let refused = cancellations(&fixture, &cel, &defaults)
            .cancel_from_stream(
                &party,
                fixture.call_id,
                &reason(),
                CallRole::Attached,
                ListenerKind::Grpc,
            )
            .await
            .expect("a party the rules refuse cancels nothing");

        assert_eq!(refused, CancelResult::NotFound, "{what}");
        assert_eq!(stop_reason_of(&fixture), None, "{what}");
    }
}

#[tokio::test]
async fn the_role_of_the_maker_reaches_no_other_cancel_an_anonymous_party_asks_by_id_or_by_key() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let cel = cel_compiler();
    let defaults = authz_defaults();
    let anonymous = caller("", "");
    let cancelling = cancellations(&fixture, &cel, &defaults);

    let by_id = cancelling
        .cancel(&anonymous, fixture.call_id, &reason())
        .await;
    let from_elsewhere = cancelling
        .cancel_on(
            &anonymous,
            fixture.call_id,
            &reason(),
            &listener("internal"),
        )
        .await;
    let by_key = cancelling
        .cancel_by_key(
            &anonymous,
            &CREATE.parse().expect("an op id"),
            "order-1",
            &reason(),
            &listener("internal"),
        )
        .await;

    assert_eq!(by_id, Ok(CancelResult::NotFound));
    assert_eq!(from_elsewhere, Ok(CancelResult::NotFound));
    assert_eq!(by_key, Err(KeyCancelRefused::AnonymousParty));
    assert_eq!(stop_reason_of(&fixture), None, "nothing was cancelled");
}

#[tokio::test]
async fn the_maker_of_a_call_nobody_holds_cancels_nothing_from_its_stream() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let cel = cel_compiler();
    let defaults = authz_defaults();

    let answered = cancellations(&fixture, &cel, &defaults)
        .cancel_from_stream(
            &calling_client(),
            CallId::generate(),
            &reason(),
            CallRole::MadeTheCall,
            ListenerKind::Grpc,
        )
        .await
        .expect("a call nobody holds is no failure");

    assert_eq!(answered, CancelResult::NotFound);
    assert_eq!(
        stop_reason_of(&fixture),
        None,
        "the call the stream belongs to is untouched"
    );
}

#[tokio::test]
async fn a_cancel_the_node_makes_for_a_call_no_backend_holds_is_not_found() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let cel = cel_compiler();
    let defaults = authz_defaults();

    let answered = cancellations(&fixture, &cel, &defaults)
        .cancel_unruled(CallId::generate(), "", &reason())
        .await
        .expect("a call nobody holds is no failure");

    assert_eq!(answered, CancelResult::NotFound);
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

const KEY: &str = "order-1";

/// A call of `Create` the Backend holds under `KEY` in the calling Client's scope, not yet claimed by any
/// responder.
async fn keyed(fixture: &CallFixture) -> NewCall {
    let call = NewCall {
        dedup: Some(DedupSpec::of(CALLING_SCOPE, KEY, [1; 32])),
        ..new_call(CallSettings::default(), fixture.clock.now())
    };
    fixture
        .backend
        .admit(call.clone())
        .await
        .expect("the keyed call is admitted");
    fixture.backend.take_calls();
    call
}

async fn cancel_by_key_as(
    fixture: &CallFixture,
    party: &Caller,
    key: &str,
) -> Result<CancelResult, KeyCancelRefused> {
    let cel = cel_compiler();
    let defaults = authz_defaults();
    cancellations(fixture, &cel, &defaults)
        .cancel_by_key(party, &op(CREATE), key, &reason(), &listener("internal"))
        .await
}

fn cancel_by_key_request() -> CancelRequest {
    CancelRequest {
        reason: WENT_AWAY.to_owned(),
        by: CALLING_CLIENT.to_owned(),
    }
}

#[tokio::test]
async fn cancelling_by_key_cancels_the_call_the_callers_own_scope_and_the_key_name() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;

    let result = cancel_by_key_as(&fixture, &calling_client(), KEY)
        .await
        .expect("the cancel reaches the call");

    assert!(
        matches!(&result, CancelResult::Finished { call_id, outcome, .. }
            if call_id == &call.call_id
                && *outcome == cancelled(call.call_id, Executed::No, 0)),
        "{result:?}"
    );
    let calls = fixture.backend.take_calls();
    assert_eq!(
        (calls.first(), calls.last()),
        (
            Some(&FakeCall::DedupRecord {
                op: op(CREATE),
                scope: CALLING_SCOPE.to_owned(),
                key: KEY.to_owned(),
            }),
            Some(&FakeCall::Cancel {
                selector: CallSelector::CallId(call.call_id),
                request: cancel_by_key_request(),
            })
        ),
        "the scope is the one the node computed for the party, never one the party named"
    );
}

#[tokio::test]
async fn cancelling_by_key_reads_the_record_and_the_call_and_cancels_the_call_it_read() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;

    cancel_by_key_as(&fixture, &calling_client(), KEY)
        .await
        .expect("the cancel reaches the call");

    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::DedupRecord {
                op: op(CREATE),
                scope: CALLING_SCOPE.to_owned(),
                key: KEY.to_owned(),
            },
            FakeCall::Call {
                call_id: call.call_id
            },
            FakeCall::Cancel {
                selector: CallSelector::CallId(call.call_id),
                request: cancel_by_key_request(),
            },
        ]
    );
}

#[tokio::test]
async fn a_key_that_moves_to_another_call_between_the_read_and_the_cancel_leaves_that_call_alone() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let authorised = keyed(&fixture).await;
    let gate = fixture.backend.hold_next_call_read();

    let party = calling_client();
    let (answer, successor) = tokio::join!(cancel_by_key_as(&fixture, &party, KEY), async {
        gate.entered().await;
        fixture
            .backend
            .cancel(
                CallSelector::CallId(authorised.call_id),
                cancel_by_key_request(),
            )
            .await
            .unwrap();
        let successor = NewCall {
            dedup: Some(DedupSpec::of(CALLING_SCOPE, KEY, [2; 32])),
            ..new_call(CallSettings::default(), fixture.clock.now())
        };
        fixture.backend.admit(successor.clone()).await.unwrap();
        gate.release();
        successor
    });

    let CancelResult::Finished {
        call_id, outcome, ..
    } = answer.unwrap()
    else {
        panic!("the cancel finds the call it was authorised for finished");
    };
    assert_eq!(
        (call_id, outcome.code()),
        (authorised.call_id, OutcomeCode::Cancelled)
    );
    assert_eq!(
        fixture.backend.state_of(&successor.call_id),
        Some(CallState::Admitted),
        "the call that holds the key now was never authorised and is untouched"
    );
}

#[tokio::test]
async fn a_party_of_another_scope_cannot_name_a_call_by_its_key() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;

    let others = [
        ("another tenant", caller("orders-app", "other")),
        ("a Client of no tenant", caller("billing-app", "")),
    ];
    for (what, party) in others {
        let answer = cancel_by_key_as(&fixture, &party, KEY)
            .await
            .expect("a party of another scope cancels nothing");

        assert_eq!(answer, CancelResult::NotFound, "{what}");
    }
    assert_eq!(
        fixture.backend.state_of(&call.call_id),
        Some(CallState::Admitted),
        "the call of the other scope is untouched"
    );
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Cancel { .. })),
        "the Backend is never asked to cancel what the party's scope does not hold"
    );
}

#[tokio::test]
async fn the_scope_of_a_cancel_by_key_is_the_one_computed_for_the_party() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;

    cancel_by_key_as(&fixture, &caller("orders-app", "other"), KEY)
        .await
        .expect("the cancel is answered");

    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::DedupRecord {
            op: op(CREATE),
            scope: "tenant:other".to_owned(),
            key: KEY.to_owned(),
        }]
    );
}

#[tokio::test]
async fn a_key_nobody_holds_is_not_found() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;

    let answer = cancel_by_key_as(&fixture, &calling_client(), "order-2")
        .await
        .expect("the cancel is answered");

    assert_eq!(answer, CancelResult::NotFound);
}

#[tokio::test]
async fn an_anonymous_party_cannot_cancel_by_key_and_the_backend_is_not_asked() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;

    let refused = cancel_by_key_as(&fixture, &caller("", ""), KEY).await;

    assert_eq!(refused, Err(KeyCancelRefused::AnonymousParty));
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_key_that_no_call_can_hold_is_refused_before_the_backend_is_asked() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let long = "k".repeat(257);
    let cases = [
        ("an empty key", "", KeyError::Empty),
        (
            "a key over the limit",
            long.as_str(),
            KeyError::TooLong { bytes: 257 },
        ),
        (
            "a key with a control character",
            "a\nb",
            KeyError::NotPrintable,
        ),
    ];

    for (what, key, error) in cases {
        let refused = cancel_by_key_as(&fixture, &calling_client(), key).await;

        assert_eq!(refused, Err(KeyCancelRefused::InvalidKey(error)), "{what}");
    }
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_cancel_by_key_of_an_op_nobody_knows_is_refused() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let cel = cel_compiler();
    let defaults = authz_defaults();

    let refused = cancellations(&fixture, &cel, &defaults)
        .cancel_by_key(
            &calling_client(),
            &op("acme.orders.v1.Orders/Missing"),
            KEY,
            &reason(),
            &listener("internal"),
        )
        .await;

    assert_eq!(refused, Err(KeyCancelRefused::Op(Rejection::UnknownOp)));
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_cluster_that_denies_every_cancel_denies_the_cancel_by_key_too() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    let cel = cel_compiler();
    let defaults = AuthzDefaultRules::compile(
        &cel,
        &AuthzDefaults {
            default_cancel: CelExpression::new("false"),
            ..config().auth.authz
        },
    )
    .expect("the test cancel default compiles");

    let answer = cancellations(&fixture, &cel, &defaults)
        .cancel_by_key(
            &calling_client(),
            &op(CREATE),
            KEY,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered");

    assert_eq!(answer, CancelResult::NotFound);
    assert_eq!(
        fixture.backend.state_of(&call.call_id),
        Some(CallState::Admitted)
    );
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Cancel { .. })),
        "the Backend is never asked to cancel what the cluster's rule denies"
    );
}

#[tokio::test]
async fn a_cancel_by_key_the_backend_did_not_take_is_reported() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;
    fixture.backend.fail(FailingMethod::Cancel, 1);

    let refused = cancel_by_key_as(&fixture, &calling_client(), KEY).await;

    assert!(
        matches!(
            refused,
            Err(KeyCancelRefused::Backend(BackendError::NotExecuted { .. }))
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_cancel_by_key_whose_record_cannot_be_read_is_reported_and_asks_nothing_more() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;
    fixture.backend.fail(FailingMethod::DedupRecord, 1);

    let refused = cancel_by_key_as(&fixture, &calling_client(), KEY).await;

    assert!(
        matches!(
            refused,
            Err(KeyCancelRefused::Backend(BackendError::NotExecuted { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::DedupRecord {
            op: op(CREATE),
            scope: CALLING_SCOPE.to_owned(),
            key: KEY.to_owned(),
        }]
    );
}

#[tokio::test]
async fn a_cancel_by_key_whose_call_cannot_be_read_is_reported_and_cancels_nothing() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    fixture.backend.fail(FailingMethod::Call, 1);

    let refused = cancel_by_key_as(&fixture, &calling_client(), KEY).await;

    assert!(
        matches!(
            refused,
            Err(KeyCancelRefused::Backend(BackendError::NotExecuted { .. }))
        ),
        "{refused:?}"
    );
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Cancel { .. }))
    );
    assert_eq!(
        fixture.backend.state_of(&call.call_id),
        Some(CallState::Admitted)
    );
}

#[tokio::test]
async fn a_cancel_by_key_of_a_call_that_already_finished_answers_its_outcome_and_changes_nothing() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    fixture.run_another(call.call_id).await;
    let attempt = AttemptRef {
        call_id: call.call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    fixture
        .backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .expect("the handler answers");
    let finished = fixture.backend.outcome_of(&call.call_id);
    fixture.backend.take_calls();

    let replay = cancel_by_key_as(&fixture, &calling_client(), KEY)
        .await
        .expect("the replay is answered");

    let expected = Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        call_id: call.call_id.to_string(),
        ..Outcome::default()
    };
    assert_eq!(finished, Some(expected.clone()));
    assert!(
        matches!(&replay, CancelResult::Finished { call_id, outcome, moved }
            if call_id == &call.call_id && *outcome == expected && moved.made == Made::Replay),
        "{replay:?}"
    );
    assert_eq!(fixture.backend.outcome_of(&call.call_id), Some(expected));
}

#[tokio::test]
async fn a_cancel_by_key_of_a_running_call_stops_its_attempt_and_leaves_the_call_running() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    fixture.run_another(call.call_id).await;
    fixture.backend.take_calls();

    let result = cancel_by_key_as(&fixture, &calling_client(), KEY)
        .await
        .expect("the cancel reaches the call");

    assert!(
        matches!(&result, CancelResult::Stopping { call_id, .. } if call_id == &call.call_id),
        "{result:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&call.call_id),
        Some(CallState::Running)
    );
    assert_eq!(fixture.backend.outcome_of(&call.call_id), None);
    assert_eq!(
        fixture
            .backend
            .attempt_of(&call.call_id)
            .and_then(|attempt| attempt.stopping)
            .map(|stopping| stopping.reason),
        Some(WENT_AWAY.to_owned())
    );
}

#[tokio::test]
async fn a_client_of_the_same_scope_may_cancel_by_key_a_call_another_client_made() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    let colleague = caller("billing-app", "acme");

    let result = cancel_by_key_as(&fixture, &colleague, KEY)
        .await
        .expect("the cancel reaches the call");

    assert!(
        matches!(&result, CancelResult::Finished { call_id, outcome, .. }
            if call_id == &call.call_id && *outcome == cancelled(call.call_id, Executed::No, 0)),
        "{result:?}"
    );
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Cancel {
            selector: CallSelector::CallId(call.call_id),
            request: CancelRequest {
                reason: WENT_AWAY.to_owned(),
                by: "billing-app".to_owned(),
            },
        })
    );
}

#[test]
fn every_refusal_of_a_cancel_by_key_has_the_outcome_the_spec_gives_it() {
    let rejected = |reason: RejectReason, detail: &str| Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        reject_reason: reason.into(),
        detail: detail.to_owned(),
        ..Outcome::default()
    };

    assert_eq!(
        KeyCancelRefused::AnonymousParty.outcome(),
        rejected(RejectReason::PermissionDenied, "permission denied")
    );
    assert_eq!(
        KeyCancelRefused::InvalidKey(KeyError::Empty).outcome(),
        rejected(
            RejectReason::InvalidArgument,
            "the idempotency key is empty"
        )
    );
    assert_eq!(
        KeyCancelRefused::Op(Rejection::UnknownOp).outcome(),
        rejected(RejectReason::NotFound, "unknown op")
    );
    assert_eq!(
        KeyCancelRefused::ScopeUnresolved.outcome(),
        rejected(
            RejectReason::InvalidArgument,
            "the party's dedup scope could not be resolved"
        )
    );
    assert_eq!(
        KeyCancelRefused::Backend(BackendError::Internal {
            source: "gone".into()
        })
        .outcome(),
        Outcome {
            code: OutcomeCode::Internal.into(),
            executed: Executed::Unknown.into(),
            detail: "internal error".to_owned(),
            ..Outcome::default()
        }
    );
}

#[tokio::test]
async fn a_record_whose_call_the_backend_no_longer_holds_is_not_found() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    fixture
        .backend
        .cancel(CallSelector::CallId(call.call_id), cancel_by_key_request())
        .await
        .expect("the call is cancelled");
    fixture
        .clock
        .advance(Duration::from_secs(3601))
        .expect("the test clock stays in range");
    fixture
        .backend
        .sweep(SweepKind::Calls, 10)
        .await
        .expect("the finished call is swept");
    fixture.backend.take_calls();

    let answer = cancel_by_key_as(&fixture, &calling_client(), KEY)
        .await
        .expect("the cancel is answered");

    assert_eq!(answer, CancelResult::NotFound);
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Cancel { .. })),
        "nothing is cancelled for a record whose call is gone"
    );
}

#[tokio::test]
async fn a_party_whose_scope_the_op_cannot_compute_is_refused_and_the_backend_is_not_asked() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    backend.store_revision(orders_revision(KEYED_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    backend.take_calls();
    let cel = cel_compiler();
    let defaults = authz_defaults();

    let refused = Cancellations::new(&backend, &*clock, CallAuthz::new(&latest, &cel, &defaults))
        .cancel_by_key(
            &calling_client(),
            &op("acme.orders.v1.Keyed/Unscoped"),
            KEY,
            &reason(),
            &listener("internal"),
        )
        .await;

    assert_eq!(refused, Err(KeyCancelRefused::ScopeUnresolved));
    assert_eq!(backend.take_calls(), Vec::new());
}

#[test]
fn two_refusals_of_a_cancel_by_key_are_equal_when_they_say_the_same_and_a_backend_error_never_is() {
    let backend_error = || {
        KeyCancelRefused::Backend(BackendError::Internal {
            source: "gone".into(),
        })
    };

    let unknown = || KeyCancelRefused::Op(Rejection::UnknownOp);

    assert_eq!(unknown(), unknown());
    assert_ne!(unknown(), KeyCancelRefused::Op(Rejection::OpNotExposed));
    assert_ne!(unknown(), KeyCancelRefused::AnonymousParty);
    assert_ne!(KeyCancelRefused::ScopeUnresolved, unknown());
    assert_ne!(backend_error(), backend_error());
}

#[tokio::test]
async fn a_cancel_by_key_of_an_op_the_listener_does_not_expose_is_answered_as_an_op_nobody_knows() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    let cel = cel_compiler();
    let defaults = authz_defaults();
    let cancellations = cancellations(&fixture, &cel, &defaults);

    let hidden = cancellations
        .cancel_by_key(
            &calling_client(),
            &op(CREATE),
            KEY,
            &reason(),
            &listener("public"),
        )
        .await
        .expect_err("the op is not exposed on the listener");
    let missing = cancellations
        .cancel_by_key(
            &calling_client(),
            &op("acme.orders.v1.Orders/Missing"),
            KEY,
            &reason(),
            &listener("public"),
        )
        .await
        .expect_err("the op does not exist");

    assert_eq!(hidden.outcome(), missing.outcome());
    assert_eq!(
        fixture.backend.state_of(&call.call_id),
        Some(CallState::Admitted),
        "the call of the hidden op is not cancelled"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        Vec::new(),
        "the Backend is not read for an op the listener hides"
    );
}

#[tokio::test]
async fn a_live_record_whose_call_the_backend_cannot_read_is_not_found_and_nothing_is_cancelled() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    fixture.backend.lose_record(call.call_id);

    let answer = cancel_by_key_as(&fixture, &calling_client(), KEY)
        .await
        .expect("the cancel is answered");

    assert_eq!(answer, CancelResult::NotFound);
    let calls = fixture.backend.take_calls();
    assert!(
        calls
            .iter()
            .any(|call| matches!(call, FakeCall::DedupRecord { .. })),
        "the record was read, so the lost call is what answered"
    );
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::Cancel { .. })),
        "nothing is cancelled for a record whose call cannot be read"
    );
}

const INVALID_ON_INTERNAL: &str = "acme.orders.v1.Orders/Slow";
const INVALID_ON_PUBLIC: &str = "acme.orders.v1.Orders/SlowPublic";
const UNREADABLE_ON_INTERNAL: &str = "acme.orders.v1.Orders/Garbled";
const UPLOAD: &str = "acme.orders.v1.Orders/Upload";
const MISSING: &str = "acme.orders.v1.Orders/Missing";

/// A call of `op_text` the Backend holds under `KEY` in the calling Client's scope, not yet claimed.
async fn keyed_of(fixture: &CallFixture, op_text: &str) -> NewCall {
    let mut call = NewCall {
        dedup: Some(DedupSpec::of(CALLING_SCOPE, KEY, [1; 32])),
        ..new_call(CallSettings::default(), fixture.clock.now())
    };
    call.op = op(op_text);
    call.record.op_id = op_text.to_owned();
    fixture
        .backend
        .admit(call.clone())
        .await
        .expect("the keyed call is admitted");
    fixture.backend.take_calls();
    call
}

async fn cancel_op_by_key(
    fixture: &CallFixture,
    op_text: &str,
    key: &str,
    on: &str,
) -> Result<CancelResult, KeyCancelRefused> {
    let cel = cel_compiler();
    let defaults = authz_defaults();
    cancellations(fixture, &cel, &defaults)
        .cancel_by_key(
            &calling_client(),
            &op(op_text),
            key,
            &reason(),
            &listener(on),
        )
        .await
}

#[tokio::test]
async fn a_call_of_an_invalid_op_the_listener_exposes_is_cancelled_by_key() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed_of(&fixture, INVALID_ON_INTERNAL).await;

    let result = cancel_op_by_key(&fixture, INVALID_ON_INTERNAL, KEY, "internal")
        .await
        .expect("a cancel is not refused because the op can no longer be called");

    assert!(
        matches!(&result, CancelResult::Finished { call_id, outcome, .. }
            if call_id == &call.call_id
                && *outcome == cancelled(call.call_id, Executed::No, 0)),
        "{result:?}"
    );
}

#[tokio::test]
async fn an_invalid_op_the_listener_hides_is_answered_as_an_op_nobody_knows() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed_of(&fixture, INVALID_ON_PUBLIC).await;

    let hidden = cancel_op_by_key(&fixture, INVALID_ON_PUBLIC, KEY, "internal")
        .await
        .expect_err("the op is not exposed on the listener");
    let missing = cancel_op_by_key(&fixture, MISSING, KEY, "internal")
        .await
        .expect_err("the op does not exist");

    assert_eq!(hidden.outcome(), missing.outcome());
    assert_eq!(
        fixture.backend.state_of(&call.call_id),
        Some(CallState::Admitted)
    );
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn an_op_exposed_only_through_a_label_the_listener_cannot_serve_is_answered_as_an_op_nobody_knows()
 {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed_of(&fixture, UPLOAD).await;

    let hidden = cancel_op_by_key(&fixture, UPLOAD, KEY, "public")
        .await
        .expect_err("the public listener cannot serve a client-streaming op");
    let missing = cancel_op_by_key(&fixture, MISSING, KEY, "public")
        .await
        .expect_err("the op does not exist");
    let exposed = cancel_op_by_key(&fixture, UPLOAD, KEY, "internal")
        .await
        .expect("the internal listener serves it");

    assert_eq!(hidden.outcome(), missing.outcome());
    assert!(
        matches!(&exposed, CancelResult::Finished { call_id, .. } if call_id == &call.call_id),
        "{exposed:?}"
    );
}

#[tokio::test]
async fn an_exposed_op_whose_options_do_not_read_has_no_scope_and_is_refused_as_invalid() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed_of(&fixture, UNREADABLE_ON_INTERNAL).await;

    let refused = cancel_op_by_key(&fixture, UNREADABLE_ON_INTERNAL, KEY, "internal").await;

    assert_eq!(refused, Err(KeyCancelRefused::Op(Rejection::OpInvalid)));
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_malformed_key_is_refused_before_the_op_is_looked_at_so_a_hidden_op_and_a_missing_one_answer_alike()
 {
    let fixture = CallFixture::admitted(CallSettings::default()).await;

    let answers = [
        cancel_op_by_key(&fixture, INVALID_ON_PUBLIC, "", "internal").await,
        cancel_op_by_key(&fixture, MISSING, "", "internal").await,
    ];

    assert_eq!(
        answers,
        [
            Err(KeyCancelRefused::InvalidKey(KeyError::Empty)),
            Err(KeyCancelRefused::InvalidKey(KeyError::Empty))
        ]
    );
}

/// Cancels `call_id` as the Client that made it, on the listener named.
async fn cancel_on_as_maker(
    fixture: &CallFixture,
    call_id: CallId,
    on: &str,
) -> Result<CancelResult, CallRefused> {
    let cel = cel_compiler();
    let defaults = authz_defaults();
    cancellations(fixture, &cel, &defaults)
        .cancel_on(&calling_client(), call_id, &reason(), &listener(on))
        .await
}

#[tokio::test]
async fn a_call_of_an_op_the_listener_hides_is_not_cancelled_by_call_id_and_the_answer_is_an_unknown_calls()
 {
    for (what, op_text) in [
        ("an op the listener does not expose", CREATE),
        (
            "an op exposed only through a label the listener cannot serve",
            UPLOAD,
        ),
    ] {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        let call_id = fixture.admit_call_of(op_text).await;
        let unknown = CallId::generate();

        let hidden = cancel_on_as_maker(&fixture, call_id, "public").await;
        let absent = cancel_on_as_maker(&fixture, unknown, "public").await;

        assert_eq!(
            (hidden, absent),
            (Ok(CancelResult::NotFound), Ok(CancelResult::NotFound)),
            "{what}"
        );
        assert_eq!(
            fixture.backend.state_of(&call_id),
            Some(CallState::Admitted),
            "{what}"
        );
        assert_eq!(
            fixture.backend.take_calls(),
            vec![
                FakeCall::Call { call_id },
                FakeCall::Call { call_id: unknown }
            ],
            "{what}: the record is read, and no cancel is sent"
        );
    }
}

#[tokio::test]
async fn a_finished_call_of_an_op_the_listener_hides_is_not_cancelled_by_call_id_and_the_answer_is_an_unknown_calls()
 {
    for (what, op_text) in [
        ("an op the listener does not expose", CREATE),
        (
            "an op exposed only through a label the listener cannot serve",
            UPLOAD,
        ),
    ] {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        let call_id = fixture.admit_call_of(op_text).await;
        fixture.complete_another(call_id, b"a secret").await;
        let unknown = CallId::generate();

        let hidden = cancel_on_as_maker(&fixture, call_id, "public").await;
        let absent = cancel_on_as_maker(&fixture, unknown, "public").await;

        assert_eq!(
            (hidden, absent),
            (Ok(CancelResult::NotFound), Ok(CancelResult::NotFound)),
            "{what}"
        );
        assert_eq!(
            fixture.backend.take_calls(),
            vec![
                FakeCall::Call { call_id },
                FakeCall::Call { call_id: unknown }
            ],
            "{what}: the record is read, and no cancel is sent"
        );
    }
}

#[tokio::test]
async fn the_listener_hides_a_call_from_a_cancel_before_the_ops_rules_are_asked() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call_id = fixture.admit_call_of(CREATE).await;
    let cel = cel_compiler();
    let defaults = authz_defaults();

    let stranger = cancellations(&fixture, &cel, &defaults)
        .cancel_on(
            &caller("billing-app", ""),
            call_id,
            &reason(),
            &listener("public"),
        )
        .await;
    let maker = cancel_on_as_maker(&fixture, call_id, "public").await;

    assert_eq!(
        (stranger, maker),
        (Ok(CancelResult::NotFound), Ok(CancelResult::NotFound))
    );
    assert_eq!(
        fixture.backend.state_of(&call_id),
        Some(CallState::Admitted)
    );
}

#[tokio::test]
async fn a_call_of_an_invalid_op_the_listener_exposes_is_still_cancelled_by_call_id() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call_id = fixture.admit_call_of(INVALID_ON_INTERNAL).await;

    let result = cancel_on_as_maker(&fixture, call_id, "internal")
        .await
        .expect("a cancel is answered");

    assert!(
        matches!(&result, CancelResult::Finished { call_id: cancelled_id, .. } if *cancelled_id == call_id),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_call_of_an_op_the_node_no_longer_knows_is_not_cancelled_by_call_id() {
    for op_text in ["acme.orders.v1.Orders/Gone", "acme.gone.v1.Gone/Gone"] {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        let call_id = fixture.admit_call_of(op_text).await;

        let answer = cancel_on_as_maker(&fixture, call_id, "internal").await;

        assert_eq!(answer, Ok(CancelResult::NotFound), "{op_text}");
        assert_eq!(
            fixture.backend.take_calls(),
            vec![FakeCall::Call { call_id }],
            "{op_text}: no cancel is sent"
        );
    }
}

#[tokio::test]
async fn a_call_of_an_exposed_op_is_cancelled_by_call_id_on_the_listener_that_exposes_it() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;

    let result = cancel_on_as_maker(&fixture, fixture.call_id, "internal")
        .await
        .expect("a cancel is answered");

    assert!(
        matches!(&result, CancelResult::Finished { call_id, .. } if *call_id == fixture.call_id),
        "{result:?}"
    );
}

const CANCEL_OPENS_AT_MICROS: i64 = 1_893_456_000_000_000;

/// The cluster's cancel rule opens at the first instant of 2030, on the wall time the rule is given.
fn cancel_opening_in_2030() -> AuthzDefaultRules {
    AuthzDefaultRules::compile(
        &cel_compiler(),
        &AuthzDefaults {
            default_cancel: CelExpression::new("now >= timestamp('2030-01-01T00:00:00Z')"),
            ..config().auth.authz
        },
    )
    .expect("the test cancel default compiles")
}

fn wall_clock_before_the_rule_opens() -> ManualClock {
    ManualClock::new(Ts::try_from(CANCEL_OPENS_AT_MICROS - 1).expect("the instant is valid"))
}

#[tokio::test]
async fn a_cancel_by_id_reads_the_wall_time_of_the_clock_the_node_gave_it() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let cel = cel_compiler();
    let defaults = cancel_opening_in_2030();
    let wall = wall_clock_before_the_rule_opens();
    let cancellations = Cancellations::new(
        &fixture.backend,
        &wall,
        CallAuthz::new(&fixture.latest, &cel, &defaults),
    );

    let a_microsecond_short = cancellations
        .cancel(&calling_client(), fixture.call_id, &reason())
        .await
        .expect("the cancel is answered");
    let stopped_short = stop_reason_of(&fixture);
    wall.advance(Duration::from_micros(1))
        .expect("the test clock stays in range");
    let at_the_instant = cancellations
        .cancel(&calling_client(), fixture.call_id, &reason())
        .await
        .expect("the cancel is answered");

    assert_eq!(a_microsecond_short, CancelResult::NotFound);
    assert_eq!(stopped_short, None);
    assert!(
        matches!(&at_the_instant, CancelResult::Stopping { call_id, .. } if *call_id == fixture.call_id),
        "at the instant the rule opens the cancel stops the call: {at_the_instant:?}"
    );
    assert_eq!(stop_reason_of(&fixture), Some(WENT_AWAY.to_owned()));
}

async fn cancel_keyed(cancellations: &Cancellations<'_>) -> CancelResult {
    cancellations
        .cancel_by_key(
            &calling_client(),
            &op(CREATE),
            KEY,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered")
}

#[tokio::test]
async fn a_cancel_by_key_reads_the_wall_time_of_the_clock_the_node_gave_it() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;
    let cel = cel_compiler();
    let defaults = cancel_opening_in_2030();
    let wall = wall_clock_before_the_rule_opens();
    let cancellations = Cancellations::new(
        &fixture.backend,
        &wall,
        CallAuthz::new(&fixture.latest, &cel, &defaults),
    );

    let a_microsecond_short = cancel_keyed(&cancellations).await;
    wall.advance(Duration::from_micros(1))
        .expect("the test clock stays in range");
    let at_the_instant = cancel_keyed(&cancellations).await;

    assert_eq!(a_microsecond_short, CancelResult::NotFound);
    assert!(
        matches!(&at_the_instant, CancelResult::Finished { outcome, .. } if outcome.code == OutcomeCode::Cancelled as i32),
        "at the instant the rule opens the cancel completes the call: {at_the_instant:?}"
    );
}

#[test]
fn a_refusal_of_the_op_keeps_the_detail_code_of_its_rejection() {
    let outcome = KeyCancelRefused::Op(Rejection::UserAuthNotAccepted).outcome();

    assert_eq!(outcome.reject_reason(), RejectReason::Unauthenticated);
    assert_eq!(outcome.detail_code, "USER_AUTH_NOT_ACCEPTED");
}

/// The records a node's audit queue appended, in the shape an operator reads them.
struct Audited {
    log: Arc<AuditLog>,
    backend: &'static FakeBackend,
}

impl Audited {
    fn new() -> Self {
        Self::with_room_for(8)
    }

    fn with_room_for(room: usize) -> Self {
        let clock = Arc::new(ManualClock::new(
            Ts::try_from(1_767_225_600_000_000).expect("the instant is valid"),
        ));
        let backend: &'static FakeBackend = Box::leak(Box::new(FakeBackend::new(clock)));
        let now: AuditClock = Arc::new(|| Some(Ts::try_from(1_767_225_600_000_000).unwrap()));
        Self {
            log: Arc::new(AuditLog::stored_in(backend, now).reading_calls_from(backend, room)),
            backend,
        }
    }

    /// The record of the fixture's call, as the Backend this log reads traces from holds it.
    async fn knows(&self, fixture: &CallFixture) {
        self.backend
            .set_record(fixture.call_id, fixture.record().await);
    }

    /// How many reads of a call's record the fixture's Backend and this log's Backend were asked for.
    fn record_reads(&self, fixture: &CallFixture) -> (usize, usize) {
        let reads = |calls: Vec<FakeCall>| {
            calls
                .iter()
                .filter(|call| matches!(call, FakeCall::Call { .. }))
                .count()
        };
        (
            reads(fixture.backend.take_calls()),
            reads(self.backend.take_calls()),
        )
    }

    /// The trace id of every record the queue took, once the queue has drained.
    async fn trace_ids(&self) -> Vec<String> {
        self.log.finish(std::future::pending()).await;
        self.backend
            .appended_audit()
            .into_iter()
            .map(|event| event.trace_id)
            .collect()
    }

    fn cancelling<'a>(
        &self,
        fixture: &'a CallFixture,
        cel: &'a CelCompiler,
        defaults: &'a AuthzDefaultRules,
    ) -> Cancellations<'a> {
        cancellations(fixture, cel, defaults).audited_by(Arc::clone(&self.log))
    }

    /// Every record the queue took, once the queue has drained.
    async fn records(&self) -> Vec<(String, String, String, String, String, String)> {
        self.log.finish(std::future::pending()).await;
        self.backend
            .appended_audit()
            .into_iter()
            .map(|event| {
                let actor = event.actor.expect("a record names its actor");
                let reason = event
                    .details
                    .expect("a record has details")
                    .fields
                    .get("reason")
                    .and_then(|value| match &value.kind {
                        Some(Kind::StringValue(text)) => Some(text.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                (
                    event.action,
                    actor.surface,
                    actor.client_id,
                    event.target,
                    event.outcome,
                    reason,
                )
            })
            .collect()
    }
}

fn recorded(surface: &str, call_id: CallId) -> (String, String, String, String, String, String) {
    (
        "call.cancelled".to_owned(),
        surface.to_owned(),
        CALLING_CLIENT.to_owned(),
        call_id.to_string(),
        "accepted".to_owned(),
        WENT_AWAY.to_owned(),
    )
}

#[tokio::test]
async fn a_cancel_a_party_makes_from_its_stream_is_audited_with_the_surface_of_its_listener() {
    for (kind, surface) in [(ListenerKind::Grpc, "grpc"), (ListenerKind::Http, "http")] {
        for role in [CallRole::MadeTheCall, CallRole::Attached] {
            let fixture = CallFixture::running(CallSettings::default()).await;
            let (cel, defaults) = (cel_compiler(), authz_defaults());
            let audit = Audited::new();

            audit
                .cancelling(&fixture, &cel, &defaults)
                .cancel_from_stream(&calling_client(), fixture.call_id, &reason(), role, kind)
                .await
                .expect("the cancel is answered");

            assert_eq!(
                audit.records().await,
                vec![recorded(surface, fixture.call_id)],
                "{surface} {role:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_standalone_cancel_by_id_is_audited_with_the_surface_of_its_listener() {
    for (name, surface) in [("internal", "grpc"), ("internal-http", "http")] {
        let fixture = CallFixture::running(CallSettings::default()).await;
        let (cel, defaults) = (cel_compiler(), authz_defaults());
        let audit = Audited::new();

        audit
            .cancelling(&fixture, &cel, &defaults)
            .cancel_on(
                &calling_client(),
                fixture.call_id,
                &reason(),
                &listener(name),
            )
            .await
            .expect("the cancel is answered");

        assert_eq!(
            audit.records().await,
            vec![recorded(surface, fixture.call_id)],
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_cancel_by_key_is_audited_with_the_call_the_key_named() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let call = keyed(&fixture).await;
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let audit = Audited::new();

    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_by_key(
            &calling_client(),
            &op(CREATE),
            KEY,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered");

    assert_eq!(audit.records().await, vec![recorded("grpc", call.call_id)]);
}

#[tokio::test]
async fn a_party_repeating_a_cancel_is_not_a_second_record() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let audit = Audited::new();
    let cancelling = audit.cancelling(&fixture, &cel, &defaults);

    for _ in 0..2 {
        cancelling
            .cancel_on(
                &calling_client(),
                fixture.call_id,
                &reason(),
                &listener("internal"),
            )
            .await
            .expect("the cancel is answered");
    }

    assert_eq!(
        audit.records().await,
        vec![recorded("grpc", fixture.call_id)],
        "the cancel that made nothing records nothing"
    );
}

#[tokio::test]
async fn a_cancel_that_found_no_call_or_was_refused_or_failed_is_not_audited() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let (_, denying) = no_cancels();
    let audit = Audited::new();
    let cancelling = audit.cancelling(&fixture, &cel, &defaults);
    let refusing = audit.cancelling(&fixture, &cel, &denying);
    let grpc = listener("internal");

    let unknown = cancelling
        .cancel_on(&calling_client(), CallId::generate(), &reason(), &grpc)
        .await;
    let refused = refusing
        .cancel_on(&calling_client(), fixture.call_id, &reason(), &grpc)
        .await;
    fixture.backend.fail(FailingMethod::Cancel, 1);
    let failed = cancelling
        .cancel_on(&calling_client(), fixture.call_id, &reason(), &grpc)
        .await;

    assert_eq!(unknown, Ok(CancelResult::NotFound));
    assert_eq!(refused, Ok(CancelResult::NotFound));
    assert!(
        matches!(
            failed,
            Err(CallRefused::Backend(BackendError::NotExecuted { .. }))
        ),
        "{failed:?}"
    );
    assert_eq!(audit.records().await, vec![]);
}

#[tokio::test]
async fn a_cancel_the_node_makes_because_the_caller_left_is_not_a_partys_cancel_and_is_not_audited()
{
    let fixture = CallFixture::running(CallSettings::default()).await;
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let audit = Audited::new();

    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_unruled(fixture.call_id, CALLING_CLIENT, &reason())
        .await
        .expect("the cancel is answered");

    assert_eq!(audit.records().await, vec![]);
}

#[tokio::test]
async fn a_cancel_whose_record_the_log_cannot_keep_is_still_answered() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let log = Arc::new(AuditLog::log_only(Arc::new(|| None)));

    let answered = cancellations(&fixture, &cel, &defaults)
        .audited_by(log)
        .cancel_on(
            &calling_client(),
            fixture.call_id,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered");

    assert!(
        matches!(answered, CancelResult::Stopping { call_id, .. } if call_id == fixture.call_id),
        "{answered:?}"
    );
}

#[tokio::test]
async fn every_cancel_a_party_makes_is_audited_in_the_trace_of_the_call() {
    for role in [CallRole::MadeTheCall, CallRole::Attached] {
        let fixture = CallFixture::running(CallSettings::default()).await;
        let (cel, defaults) = (cel_compiler(), authz_defaults());
        let audit = Audited::new();
        audit.knows(&fixture).await;

        audit
            .cancelling(&fixture, &cel, &defaults)
            .cancel_from_stream(
                &calling_client(),
                fixture.call_id,
                &reason(),
                role,
                ListenerKind::Grpc,
            )
            .await
            .expect("the cancel is answered");

        assert_eq!(
            audit.trace_ids().await,
            vec![CALL_TRACE_ID.to_owned()],
            "from its stream, {role:?}"
        );
    }

    let fixture = CallFixture::running(CallSettings::default()).await;
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let audit = Audited::new();
    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_on(
            &calling_client(),
            fixture.call_id,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered");
    assert_eq!(
        audit.trace_ids().await,
        vec![CALL_TRACE_ID.to_owned()],
        "by call id"
    );

    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;
    let audit = Audited::new();
    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_by_key(
            &calling_client(),
            &op(CREATE),
            KEY,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered");
    assert_eq!(
        audit.trace_ids().await,
        vec![CALL_TRACE_ID.to_owned()],
        "by key"
    );
}

#[tokio::test]
async fn a_party_that_read_the_call_to_cancel_it_reads_it_no_more_for_the_trace_of_the_audit_record()
 {
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let fixture = CallFixture::running(CallSettings::default()).await;
    let audit = Audited::new();
    fixture.backend.take_calls();
    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_from_stream(
            &calling_client(),
            fixture.call_id,
            &reason(),
            CallRole::Attached,
            ListenerKind::Grpc,
        )
        .await
        .expect("the cancel is answered");
    assert_eq!(audit.trace_ids().await, vec![CALL_TRACE_ID.to_owned()]);
    assert_eq!(audit.record_reads(&fixture), (1, 0), "attached, by stream");

    let fixture = CallFixture::running(CallSettings::default()).await;
    let audit = Audited::new();
    fixture.backend.take_calls();
    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_on(
            &calling_client(),
            fixture.call_id,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered");
    assert_eq!(audit.trace_ids().await, vec![CALL_TRACE_ID.to_owned()]);
    assert_eq!(audit.record_reads(&fixture), (1, 0), "by call id");

    let fixture = CallFixture::admitted(CallSettings::default()).await;
    keyed(&fixture).await;
    let audit = Audited::new();
    fixture.backend.take_calls();
    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_by_key(
            &calling_client(),
            &op(CREATE),
            KEY,
            &reason(),
            &listener("internal"),
        )
        .await
        .expect("the cancel is answered");
    assert_eq!(audit.trace_ids().await, vec![CALL_TRACE_ID.to_owned()]);
    assert_eq!(audit.record_reads(&fixture), (1, 0), "by key");
}

#[tokio::test]
async fn the_cancel_of_the_maker_of_a_call_answers_while_the_read_of_its_trace_is_still_held() {
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let fixture = CallFixture::running(CallSettings::default()).await;
    let audit = Audited::new();
    audit.knows(&fixture).await;
    let read = audit.backend.hold_next_call_read();

    let answered = tokio::time::timeout(
        Duration::from_secs(20),
        audit
            .cancelling(&fixture, &cel, &defaults)
            .cancel_from_stream(
                &calling_client(),
                fixture.call_id,
                &reason(),
                CallRole::MadeTheCall,
                ListenerKind::Grpc,
            ),
    )
    .await
    .expect("the answer does not wait for the read of the trace")
    .expect("the cancel is answered");

    assert!(
        matches!(answered, CancelResult::Stopping { call_id, .. } if call_id == fixture.call_id),
        "{answered:?}"
    );
    tokio::time::timeout(Duration::from_secs(20), read.entered())
        .await
        .expect("the read of the trace is made");
    assert_eq!(
        audit.backend.appended_audit(),
        Vec::new(),
        "not recorded yet"
    );
    read.release();
    assert_eq!(audit.trace_ids().await, vec![CALL_TRACE_ID.to_owned()]);
}

#[tokio::test]
async fn a_repeat_of_the_makers_cancel_reads_nothing_and_records_nothing() {
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let fixture = CallFixture::running(CallSettings::default()).await;
    let audit = Audited::new();
    audit.knows(&fixture).await;
    for _cancel in 0..2 {
        audit
            .cancelling(&fixture, &cel, &defaults)
            .cancel_from_stream(
                &calling_client(),
                fixture.call_id,
                &reason(),
                CallRole::MadeTheCall,
                ListenerKind::Grpc,
            )
            .await
            .expect("the cancel is answered");
    }

    assert_eq!(audit.trace_ids().await, vec![CALL_TRACE_ID.to_owned()]);
    assert_eq!(
        audit.record_reads(&fixture).1,
        1,
        "one read, for the cancel that took effect"
    );
}

#[tokio::test]
async fn a_cancel_whose_record_cannot_be_read_is_recorded_with_no_trace() {
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let fixture = CallFixture::running(CallSettings::default()).await;
    let audit = Audited::new();
    audit.backend.lose_record(fixture.call_id);

    audit
        .cancelling(&fixture, &cel, &defaults)
        .cancel_from_stream(
            &calling_client(),
            fixture.call_id,
            &reason(),
            CallRole::MadeTheCall,
            ListenerKind::Grpc,
        )
        .await
        .expect("the cancel is answered");

    assert_eq!(audit.trace_ids().await, vec![String::new()]);
}

#[tokio::test]
async fn a_record_that_finds_the_limit_of_late_reads_reached_is_made_at_once_with_no_trace() {
    let (cel, defaults) = (cel_compiler(), authz_defaults());
    let audit = Audited::with_room_for(1);
    let held = CallFixture::running(CallSettings::default()).await;
    let other = CallFixture::running(CallSettings::default()).await;
    audit.knows(&held).await;
    audit.knows(&other).await;
    let read = audit.backend.hold_next_call_read();
    for (index, fixture) in [&held, &other].into_iter().enumerate() {
        audit
            .cancelling(fixture, &cel, &defaults)
            .cancel_from_stream(
                &calling_client(),
                fixture.call_id,
                &reason(),
                CallRole::MadeTheCall,
                ListenerKind::Grpc,
            )
            .await
            .expect("the cancel is answered");
        if index == 0 {
            tokio::time::timeout(Duration::from_secs(20), read.entered())
                .await
                .expect("the first read is made");
        }
    }

    read.release();

    assert_eq!(
        audit.trace_ids().await,
        vec![String::new(), CALL_TRACE_ID.to_owned()],
        "the second was recorded at once, the first when its read answered"
    );
}
