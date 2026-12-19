use crate::dispatch::retry_timers::RetryTimers;
use crate::payload_seal::PayloadSeal;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallSelector, CancelRequest, ClaimId, ClaimRequest, Completion, DispatchSpec, ExpiryKind,
    ExpirySubject, NewCall, Registration, Resolve, ResolveReason, ResolveTarget, Target,
    Transition,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, RegId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Executed, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot, policy_snapshot};
use ostrel_values::{NodeId, Ts};
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, Value};

use ostrel_backend::{BackendError, ManualClock};

use super::*;
use crate::test_backend::{CompleteReply, FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{
    A_QUARTER_SECOND, BroadcastFixture, CallSettings, LOCAL_START_MICROS, SERVED_CONTRACT,
    UNTOUCHED_BRANCH, a_quarter_second_after, backend_clock, jittered_fully, orders_revision,
    synced_revisions,
};
use ostrel_backend::types::CallState;
use ostrel_gateway_proto::detail_code::{INVALID_RESPONSE, UNDECLARED_ERROR};
use ostrel_gateway_proto::ostrel::{Delivery, Jitter, RetryOn};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const OUT_OF_STOCK: &str = "acme.orders.v1.OutOfStock";
const ORDER: &str = "acme.orders.v1.Order";
const LEASE_TTL: Duration = Duration::from_secs(30);

/// A node whose responder claimed the attempt of one call of `Create`.
struct Fixture {
    clock: Arc<ManualClock>,
    backend: FakeBackend,
    latest: Arc<LatestRevisions>,
    session: SessionId,
    attempt: AttemptRef,
    call_id: CallId,
}

fn session(name: &str) -> SessionId {
    SessionId::try_from(name).expect("the test session id is not empty")
}

/// A call of `Create` whose snapshot declares `OutOfStock` and allows the `max_attempts` attempts.
fn new_call(max_attempts: u32, max_response_bytes: u64) -> NewCall {
    let call_id = CallId::generate();
    NewCall {
        forwarded_token: None,
        call_id,
        op: CREATE.parse().expect("the test op id is valid"),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: CREATE.to_owned(),
            contract: "acme.orders.v1".to_owned(),
            revision: 1,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                errors: vec![OUT_OF_STOCK.to_owned()],
                max_response_bytes,
                retry: Some(policy_snapshot::Retry {
                    max_attempts,
                    ..policy_snapshot::Retry::default()
                }),
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        deadline: Ts::try_from(LOCAL_START_MICROS + 3_600_000_000).expect("the deadline is valid"),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
    }
}

async fn fixture() -> Fixture {
    fixture_of(new_call(1, 1024)).await
}

async fn fixture_of(call: NewCall) -> Fixture {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    backend.store_revision(orders_revision(SERVED_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let reg_id = RegId::generate();
    let session = session("session-1");
    backend
        .register(Registration {
            reg_id,
            client_id: "orders-app".to_owned(),
            session_id: session.clone(),
            node_id: NodeId::generate(),
            group: "eu".parse().expect("the test group name is valid"),
            ops: vec![CREATE.parse().expect("the test op id is valid")],
            capacity: 4,
            labels: BTreeMap::new(),
            lease_ttl: LEASE_TTL,
            sdk: None,
        })
        .await
        .expect("the test registration is accepted");
    let call_id = call.call_id;
    let deadline = call.deadline;
    backend
        .admit(call)
        .await
        .expect("the test call is admitted");
    backend
        .dispatch(
            &call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Group {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    branch: Branch::Unicast,
                    group: "eu".parse().expect("the test group name is valid"),
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: deadline,
                avoid_session: None,
                collect: None,
            },
        )
        .await
        .expect("the test call is queued");
    let invocations = backend
        .claim_invocations(ClaimRequest {
            claim_id: ClaimId::try_from("claim-1").expect("the test claim id is not empty"),
            reg_id,
            session_id: session.clone(),
            node_id: NodeId::generate(),
            max: 4,
            lease_ttl: LEASE_TTL,
            continuation: None,
        })
        .await
        .expect("the test claim is answered");
    let attempt = invocations
        .invocations
        .first()
        .expect("the claim takes the queued invocation")
        .attempt_ref
        .clone();
    backend.take_calls();
    Fixture {
        clock,
        backend,
        latest,
        session,
        attempt,
        call_id,
    }
}

async fn complete(fixture: &Fixture, reported: ReportedResult) -> Result<(), ResultRefused> {
    complete_in_session(fixture, &fixture.session.clone(), reported).await
}

async fn complete_in_session(
    fixture: &Fixture,
    session: &SessionId,
    reported: ReportedResult,
) -> Result<(), ResultRefused> {
    complete_attempt(
        &fixture.backend,
        &fixture.latest,
        session,
        &fixture.attempt,
        reported,
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await
}

fn pool() -> DescriptorPool {
    DescriptorPool::decode(orders_revision(SERVED_CONTRACT, 1).descriptor_set.as_ref())
        .expect("the test descriptor set decodes")
}

fn encoded(type_name: &str, field: &str, text: &str) -> Vec<u8> {
    let pool = pool();
    let descriptor = pool
        .get_message_by_name(type_name)
        .expect("the test message is declared");
    let mut message = DynamicMessage::new(descriptor);
    message.set_field_by_name(field, Value::String(text.to_owned()));
    message.encode_to_vec()
}

fn outcome_of(fixture: &Fixture) -> Option<Outcome> {
    fixture
        .backend
        .attempt_of(&fixture.call_id)
        .and_then(|attempt| attempt.outcome)
}

#[tokio::test]
async fn a_response_that_validates_completes_the_call_executed_yes() {
    let fixture = fixture().await;

    let accepted = complete(
        &fixture,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
    )
    .await;

    assert_eq!(accepted, Ok(()));
    assert_eq!(
        outcome_of(&fixture),
        Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            ..Outcome::default()
        })
    );
    assert_eq!(
        fixture.backend.expiry_entry(
            ExpiryKind::AttemptLease,
            &ExpirySubject::Attempt(fixture.attempt.clone())
        ),
        None,
        "the attempt's lease entry goes with it"
    );
}

#[tokio::test]
async fn a_declared_error_completes_the_call_executed_yes() {
    let fixture = fixture().await;

    let accepted = complete(
        &fixture,
        ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload: encoded(OUT_OF_STOCK, "sku", "A-1"),
            retryable: false,
            message: "no stock left".to_owned(),
        },
    )
    .await;

    assert_eq!(accepted, Ok(()));
    let outcome = outcome_of(&fixture).expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::AppError));
    assert_eq!(outcome.executed, i32::from(Executed::Yes));
}

#[tokio::test]
async fn a_retryable_declared_error_completes_the_call_executed_no() {
    let fixture = fixture().await;

    complete(
        &fixture,
        ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload: encoded(OUT_OF_STOCK, "sku", "A-1"),
            retryable: true,
            message: String::new(),
        },
    )
    .await
    .expect("the result is accepted");

    let outcome = outcome_of(&fixture).expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::AppError));
    assert_eq!(
        outcome.executed,
        i32::from(Executed::No),
        "a retryable declared error vouches that nothing was committed"
    );
}

#[tokio::test]
async fn a_response_that_does_not_validate_ends_the_attempt_invalid_response() {
    let fixture = fixture().await;

    complete(&fixture, ReportedResult::Response(vec![0xff, 0xff]))
        .await
        .expect("the node accepts the failure it made of the result");

    let outcome = outcome_of(&fixture).expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::ResponderFailed));
    assert_eq!(outcome.detail_code, INVALID_RESPONSE);
    assert_eq!(
        outcome.executed,
        i32::from(Executed::Unknown),
        "the handler ran, so whether it committed anything is unknown"
    );
}

#[tokio::test]
async fn an_undeclared_error_ends_the_attempt_undeclared_error() {
    let fixture = fixture().await;

    complete(
        &fixture,
        ReportedResult::AppError {
            r#type: ORDER.to_owned(),
            payload: encoded(ORDER, "id", "o-1"),
            retryable: false,
            message: String::new(),
        },
    )
    .await
    .expect("the node accepts the failure it made of the result");

    let outcome = outcome_of(&fixture).expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::ResponderFailed));
    assert_eq!(outcome.detail_code, UNDECLARED_ERROR);
    assert_eq!(outcome.executed, i32::from(Executed::Unknown));
}

#[tokio::test]
async fn a_handler_failure_reaches_the_caller_sanitized() {
    let fixture = fixture().await;

    complete(
        &fixture,
        ReportedResult::Failure {
            detail: "Error: boom\n  at Orders.create".to_owned(),
            detail_code: "HANDLER_PANICKED".to_owned(),
        },
    )
    .await
    .expect("a handler failure is accepted");

    let outcome = outcome_of(&fixture).expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::ResponderFailed));
    assert_eq!(outcome.detail, "Error: boom  at Orders.create");
    assert_eq!(outcome.detail_code, "HANDLER_PANICKED");
    assert_eq!(outcome.executed, i32::from(Executed::Unknown));
}

async fn cancel_by_caller(fixture: &Fixture) {
    fixture
        .backend
        .cancel(
            CallSelector::CallId(fixture.call_id),
            CancelRequest {
                reason: "CALLER".to_owned(),
                by: "orders-app".to_owned(),
            },
        )
        .await
        .expect("the running call is asked to stop");
}

#[tokio::test]
async fn an_acknowledged_cancel_ends_a_stopping_attempt_cancelled() {
    let fixture = fixture().await;
    cancel_by_caller(&fixture).await;

    complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect("a cancel acknowledgement is accepted");

    let outcome = outcome_of(&fixture).expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::Cancelled));
    assert_eq!(outcome.executed, i32::from(Executed::Unknown));
}

#[tokio::test]
async fn a_cancel_a_responder_never_needed_to_acknowledge_fails_its_attempt() {
    let fixture = fixture().await;

    complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the result is recorded");

    let outcome = outcome_of(&fixture).expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::ResponderFailed));
    assert_eq!(outcome.detail_code, "UNREQUESTED_CANCEL");
}

#[tokio::test]
async fn a_cancel_nobody_asked_for_is_retried_by_the_policy_of_an_at_least_once_call() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    let next = retry_one_second_from_now(&fixture);

    complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the result is recorded");

    assert!(
        fixture.backend.take_calls().iter().any(|call| matches!(
            call,
            FakeCall::Complete {
                result: AttemptResult::Cancelled,
                next: sent,
                ..
            } if *sent == next
        )),
        "the retry rule is asked about RESPONDER_FAILED"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff)
    );
}

#[tokio::test]
async fn a_cancel_nobody_asked_for_is_not_retried_where_the_policy_does_not_retry_a_failure() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtLeastOnce,
        &[RetryOn::AppErrorRetryable],
    ))
    .await;

    complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the result is recorded");

    assert!(fixture.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete {
            next: Next::Final,
            ..
        }
    )));
    let outcome = outcome_of(&fixture).expect("the call ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::ResponderFailed));
    assert_eq!(outcome.detail_code, "UNREQUESTED_CANCEL");
}

#[tokio::test]
async fn a_cancel_nobody_asked_for_is_never_retried_by_an_at_most_once_call() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtMostOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;

    complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the result is recorded");

    assert!(fixture.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete {
            next: Next::Final,
            ..
        }
    )));
    let outcome = outcome_of(&fixture).expect("the call ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::ResponderFailed));
    assert_eq!(outcome.detail_code, "UNREQUESTED_CANCEL");
}

fn call_with_an_attempt_timeout(retry_on: &[RetryOn]) -> NewCall {
    let mut call = retrying_call(2, Delivery::AtLeastOnce, retry_on);
    call.record
        .policy
        .as_mut()
        .expect("the test call has a policy")
        .attempt_timeout_ms = Some(10_000);
    call
}

async fn timed_out_with(fixture: &Fixture, next: Next) {
    fixture.clock.advance(Duration::from_secs(11)).unwrap();
    let applied = fixture
        .backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptTimedOut,
            target: ResolveTarget::Attempt(fixture.attempt.clone()),
            next,
        })
        .await
        .expect("the timeout is resolved");
    assert!(matches!(applied, Transition::Applied(_)), "{applied:?}");
}

async fn acknowledged_cancel_is_final_with(fixture: &Fixture, outcome: OutcomeCode) {
    complete(fixture, ReportedResult::Cancelled)
        .await
        .expect("the result is recorded");

    assert!(
        fixture.backend.take_calls().iter().any(|call| matches!(
            call,
            FakeCall::Complete {
                next: Next::Final,
                ..
            }
        )),
        "the acknowledgement is sent with a final continuation"
    );
    assert_eq!(
        fixture
            .backend
            .outcome_of(&fixture.call_id)
            .map(|call| (call.code, call.executed)),
        Some((i32::from(outcome), i32::from(Executed::Unknown))),
        "the call ends with the outcome that was pending"
    );
    assert_eq!(
        outcome_of(fixture).map(|attempt| attempt.code),
        Some(i32::from(OutcomeCode::Cancelled)),
        "and the attempt with the cancel it acknowledged"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
}

#[tokio::test]
async fn the_acknowledgement_of_a_cancel_that_was_asked_for_is_final_whatever_the_policy() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    cancel_by_caller(&fixture).await;

    acknowledged_cancel_is_final_with(&fixture, OutcomeCode::Cancelled).await;
}

#[tokio::test]
async fn the_acknowledgement_of_a_stop_the_deadline_asked_for_is_final_whatever_the_policy() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    fixture.clock.advance(Duration::from_secs(3_600)).unwrap();
    let applied = fixture
        .backend
        .resolve(Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Call(fixture.call_id),
            next: Next::Final,
        })
        .await
        .expect("the deadline is resolved");
    assert!(matches!(applied, Transition::Applied(_)), "{applied:?}");

    acknowledged_cancel_is_final_with(&fixture, OutcomeCode::DeadlineExceeded).await;
}

#[tokio::test]
async fn the_acknowledgement_of_the_stop_of_a_timed_out_attempt_that_is_not_retried_is_final() {
    let fixture = fixture_of(call_with_an_attempt_timeout(&[RetryOn::ResponderFailed])).await;
    timed_out_with(
        &fixture,
        Next::Stop {
            pending_outcome: Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                ..Outcome::default()
            },
        },
    )
    .await;

    acknowledged_cancel_is_final_with(&fixture, OutcomeCode::DeadlineExceeded).await;
}

#[tokio::test]
async fn the_acknowledgement_of_the_stop_of_a_timed_out_attempt_that_is_retried_is_final_and_the_retry_stays()
 {
    let fixture = fixture_of(call_with_an_attempt_timeout(&[RetryOn::AttemptTimeout])).await;
    let retry_at =
        Ts::try_from(fixture.backend.now_micros() + 12_000_000).expect("the test instant is valid");
    timed_out_with(&fixture, Next::StopAndRetryAt(retry_at)).await;

    complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect("the result is recorded");

    assert!(
        fixture.backend.take_calls().iter().any(|call| matches!(
            call,
            FakeCall::Complete {
                next: Next::Final,
                ..
            }
        )),
        "the acknowledgement is sent with a final continuation"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff),
        "the retry the timeout scheduled is still scheduled"
    );
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), None);
}

#[tokio::test]
async fn a_result_for_an_attempt_no_session_ever_claimed_is_unknown() {
    let fixture = fixture().await;
    let unknown = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };

    let refused = complete_attempt(
        &fixture.backend,
        &fixture.latest,
        &fixture.session,
        &unknown,
        ReportedResult::Cancelled,
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await;

    assert_eq!(refused, Err(ResultRefused::UnknownAttempt));
    assert_eq!(
        refused.unwrap_err().ack(),
        ResultAck {
            accepted: false,
            retry: false
        }
    );
}

#[tokio::test]
async fn a_result_for_an_attempt_of_another_session_is_unknown() {
    let fixture = fixture().await;

    let refused =
        complete_in_session(&fixture, &session("session-2"), ReportedResult::Cancelled).await;

    assert_eq!(refused, Err(ResultRefused::UnknownAttempt));
    assert_eq!(outcome_of(&fixture), None, "the attempt is untouched");
}

#[tokio::test]
async fn a_different_result_for_an_attempt_that_already_completed_is_refused_as_already_completed()
{
    let fixture = fixture().await;
    complete(
        &fixture,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
    )
    .await
    .expect("the first result is accepted");

    let refused = complete(&fixture, ReportedResult::Cancelled).await;

    assert_eq!(refused, Err(ResultRefused::AlreadyCompleted));
    assert_eq!(
        refused.unwrap_err().ack(),
        ResultAck {
            accepted: false,
            retry: false
        }
    );
}

#[tokio::test]
async fn a_result_that_replays_the_one_the_attempt_completed_with_is_accepted_again() {
    let fixture = fixture().await;
    let response = ReportedResult::Response(encoded(ORDER, "id", "o-1"));
    complete(&fixture, response.clone())
        .await
        .expect("the first result is accepted");

    let replayed = complete(&fixture, response).await;

    assert_eq!(replayed, Ok(()));
}

#[tokio::test]
async fn a_result_the_backend_already_completed_elsewhere_is_not_retried() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_completes(vec![CompleteReply::Answer(Box::new(
            Completion::AlreadyCompleted,
        ))]);

    let refused = complete(&fixture, ReportedResult::Cancelled).await;

    assert_eq!(refused, Err(ResultRefused::AlreadyCompleted));
    assert_eq!(
        refused.unwrap_err().ack(),
        ResultAck {
            accepted: false,
            retry: false
        }
    );
}

#[tokio::test]
async fn a_result_the_backend_reports_gone_is_an_unknown_attempt() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_completes(vec![CompleteReply::Answer(Box::new(Completion::Gone))]);

    let refused = complete(&fixture, ReportedResult::Cancelled).await;

    assert_eq!(refused, Err(ResultRefused::UnknownAttempt));
}

#[tokio::test]
async fn a_backend_the_node_cannot_reach_asks_the_responder_to_deliver_the_result_again() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_completes(vec![CompleteReply::NotExecuted]);

    let refused = complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect_err("the Backend was never written to");

    assert!(
        matches!(&refused, ResultRefused::Backend(error) if error.is_retryable()),
        "{refused:?}"
    );
    assert_eq!(
        refused.ack(),
        ResultAck {
            accepted: false,
            retry: true
        },
        "this is the one place a node asks an SDK to retry"
    );
}

#[tokio::test]
async fn a_call_the_node_cannot_read_asks_the_responder_to_deliver_the_result_again() {
    let fixture = fixture().await;
    fixture.backend.fail(FailingMethod::Call, 1);

    let refused = complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect_err("the record could not be read");

    assert_eq!(
        refused.ack(),
        ResultAck {
            accepted: false,
            retry: true
        }
    );
}

#[tokio::test]
async fn a_backend_failure_no_repetition_fixes_does_not_ask_for_a_retry() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_completes(vec![CompleteReply::Internal]);

    let refused = complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect_err("the Backend refused the result");

    assert_eq!(
        refused.ack(),
        ResultAck {
            accepted: false,
            retry: false
        }
    );
}

/// A call of `Create` that allows `max_attempts` attempts, waits one second before the first retry and
/// retries the outcomes of `retry_on`.
fn retrying_call(max_attempts: u32, delivery: Delivery, retry_on: &[RetryOn]) -> NewCall {
    let mut call = new_call(max_attempts, 1024);
    call.record.trace = Some(ostrel_gateway_proto::ostrel::gateway::v1::TraceContext {
        traceparent: format!(
            "00-{}-00f067aa0ba902b7-01",
            crate::test_support::CALL_TRACE_ID
        ),
        ..ostrel_gateway_proto::ostrel::gateway::v1::TraceContext::default()
    });
    let policy = call
        .record
        .policy
        .as_mut()
        .expect("the test call has a policy");
    policy.delivery = delivery.into();
    policy.retry = Some(policy_snapshot::Retry {
        max_attempts,
        backoff: Some(policy_snapshot::Backoff {
            initial_ms: 1000,
            multiplier: 2.0,
            max_ms: 30_000,
            jitter: Jitter::None.into(),
        }),
        retry_on: retry_on.iter().map(|value| i32::from(*value)).collect(),
        prefer_different_responder: false,
    });
    call
}

fn retry_one_second_from_now(fixture: &Fixture) -> Next {
    Next::RetryAt(
        Ts::try_from(fixture.backend.now_micros() + 1_000_000).expect("the test instant is valid"),
    )
}

#[tokio::test]
async fn a_reported_retryable_error_is_retried_at_the_time_the_injected_draw_gives() {
    let mut call = retrying_call(2, Delivery::AtMostOnce, &[RetryOn::AppErrorRetryable]);
    jittered_fully(
        call.record
            .policy
            .as_mut()
            .expect("the test call has a policy"),
    );
    let fixture = fixture_of(call).await;
    let retry_at = a_quarter_second_after(
        Ts::try_from(fixture.backend.now_micros()).expect("the test instant is valid"),
    );

    let accepted = complete_attempt(
        &fixture.backend,
        &fixture.latest,
        &fixture.session,
        &fixture.attempt,
        ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload: encoded(OUT_OF_STOCK, "sku", "A-1"),
            retryable: true,
            message: String::new(),
        },
        &A_QUARTER_SECOND,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await;

    assert_eq!(accepted, Ok(()));
    assert_eq!(
        sent_with(&fixture, &fixture.attempt),
        vec![Next::RetryAt(retry_at)]
    );
}

#[tokio::test]
async fn a_declared_error_that_is_retryable_is_completed_with_the_retry_of_the_policy() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtMostOnce,
        &[RetryOn::AppErrorRetryable],
    ))
    .await;
    let next = retry_one_second_from_now(&fixture);

    let accepted = complete(
        &fixture,
        ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload: encoded(OUT_OF_STOCK, "sku", "A-1"),
            retryable: true,
            message: String::new(),
        },
    )
    .await;

    assert_eq!(accepted, Ok(()));
    assert!(fixture.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete { next: sent, .. } if *sent == next
    )));
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff)
    );
}

#[tokio::test]
async fn a_declared_error_that_is_not_retryable_is_completed_final_whatever_the_policy() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtMostOnce,
        &[RetryOn::AppErrorRetryable],
    ))
    .await;

    complete(
        &fixture,
        ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload: encoded(OUT_OF_STOCK, "sku", "A-1"),
            retryable: false,
            message: String::new(),
        },
    )
    .await
    .expect("the result is accepted");

    assert!(fixture.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete {
            next: Next::Final,
            ..
        }
    )));
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
}

#[tokio::test]
async fn a_failure_of_an_at_least_once_call_is_completed_with_the_retry_of_the_policy() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    let next = retry_one_second_from_now(&fixture);

    complete(
        &fixture,
        ReportedResult::Failure {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
        },
    )
    .await
    .expect("the result is accepted");

    assert!(fixture.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete { next: sent, .. } if *sent == next
    )));
}

#[tokio::test]
async fn a_failure_of_an_at_most_once_call_is_never_retried() {
    let fixture = fixture_of(retrying_call(
        2,
        Delivery::AtMostOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;

    complete(
        &fixture,
        ReportedResult::Failure {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
        },
    )
    .await
    .expect("the result is accepted");

    assert!(fixture.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete {
            next: Next::Final,
            ..
        }
    )));
}

#[tokio::test]
async fn a_response_is_never_retried() {
    let fixture = fixture_of(retrying_call(
        3,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed, RetryOn::AppErrorRetryable],
    ))
    .await;

    complete(
        &fixture,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
    )
    .await
    .expect("the result is accepted");

    assert!(fixture.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete {
            next: Next::Final,
            ..
        }
    )));
}

#[tokio::test]
async fn a_record_without_a_policy_snapshot_is_refused_as_unreadable() {
    let fixture = fixture().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers")
        .expect("the call exists");
    record.init.policy = None;
    fixture.backend.set_record(fixture.call_id, record);

    let refused = complete(&fixture, ReportedResult::Cancelled)
        .await
        .expect_err("a record without a snapshot describes no call");

    assert_eq!(
        refused,
        ResultRefused::Unreadable(UnreadableRecord::NoPolicySnapshot {
            call_id: fixture.call_id
        })
    );
    assert_eq!(
        refused.ack(),
        ResultAck {
            accepted: false,
            retry: false
        }
    );
}

#[tokio::test]
async fn a_record_naming_something_other_than_an_op_is_refused_as_unreadable() {
    let fixture = fixture().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers")
        .expect("the call exists");
    record.init.op_id = "Orders/Create".to_owned();
    fixture.backend.set_record(fixture.call_id, record);

    let refused = complete(
        &fixture,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
    )
    .await
    .expect_err("the record names no op");

    assert_eq!(
        refused,
        ResultRefused::Unreadable(UnreadableRecord::OpNotAnOpId {
            call_id: fixture.call_id,
            named: "Orders/Create".to_owned(),
            error: "Orders/Create"
                .parse::<OpId>()
                .expect_err("it is not an op id"),
        })
    );
}

#[tokio::test]
async fn a_record_naming_revision_zero_is_refused_as_unreadable() {
    let fixture = fixture().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers")
        .expect("the call exists");
    record.init.revision = 0;
    fixture.backend.set_record(fixture.call_id, record);

    let refused = complete(&fixture, ReportedResult::Response(Vec::new()))
        .await
        .expect_err("no revision 0 exists");

    assert_eq!(
        refused,
        ResultRefused::Unreadable(UnreadableRecord::RevisionZero {
            call_id: fixture.call_id
        })
    );
}

#[tokio::test]
async fn a_contract_the_node_no_longer_holds_asks_the_responder_to_deliver_the_result_again() {
    let fixture = fixture().await;
    let latest = Arc::new(LatestRevisions::new(crate::test_support::rules()));

    let refused = complete_attempt(
        &fixture.backend,
        &latest,
        &fixture.session,
        &fixture.attempt,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await
    .expect_err("the node holds no revision of the contract");

    assert_eq!(
        refused,
        ResultRefused::SchemaUnavailable {
            call_id: fixture.call_id
        }
    );
    assert_eq!(
        refused.ack(),
        ResultAck {
            accepted: false,
            retry: true
        },
        "another node may still hold the contract"
    );
}

#[tokio::test]
async fn a_cancel_acknowledgement_needs_no_schema() {
    let fixture = fixture().await;
    cancel_by_caller(&fixture).await;
    let latest = Arc::new(LatestRevisions::new(crate::test_support::rules()));

    let accepted = complete_attempt(
        &fixture.backend,
        &latest,
        &fixture.session,
        &fixture.attempt,
        ReportedResult::Cancelled,
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await;

    assert_eq!(
        accepted,
        Ok(()),
        "a stopping attempt must be able to end even when the contract is gone"
    );
}

#[test]
fn two_refusals_are_equal_only_when_they_hold_the_same_thing() {
    let call_id = CallId::generate();
    let other = CallId::generate();
    let backend = || {
        ResultRefused::Backend(BackendError::Invalid {
            detail: "refused".to_owned(),
        })
    };

    assert_eq!(ResultRefused::UnknownAttempt, ResultRefused::UnknownAttempt);
    assert_eq!(
        ResultRefused::SchemaUnavailable { call_id },
        ResultRefused::SchemaUnavailable { call_id }
    );
    assert_ne!(
        ResultRefused::UnknownAttempt,
        ResultRefused::AlreadyCompleted
    );
    assert_ne!(
        ResultRefused::SchemaUnavailable { call_id },
        ResultRefused::SchemaUnavailable { call_id: other }
    );
    assert_ne!(
        backend(),
        backend(),
        "a Backend error carries a cause no other error shares"
    );
}

#[tokio::test]
async fn a_result_for_a_branch_a_unicast_call_has_not_is_unknown() {
    let fixture = fixture().await;
    let branched = AttemptRef {
        branch: "eu".parse().expect("the test branch is a group name"),
        ..fixture.attempt.clone()
    };

    let refused = complete_attempt(
        &fixture.backend,
        &fixture.latest,
        &fixture.session,
        &branched,
        ReportedResult::Cancelled,
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await;

    assert_eq!(refused, Err(ResultRefused::UnknownAttempt));
}

#[tokio::test]
async fn a_call_whose_op_is_invalid_asks_the_responder_to_deliver_the_result_again() {
    let fixture = fixture().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers")
        .expect("the call exists");
    record.init.op_id = "acme.orders.v1.Orders/Slow".to_owned();
    fixture.backend.set_record(fixture.call_id, record);

    let refused = complete(
        &fixture,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
    )
    .await
    .expect_err("Slow is INVALID under the test config, so no result of it validates");

    assert_eq!(
        refused,
        ResultRefused::SchemaUnavailable {
            call_id: fixture.call_id
        }
    );
}

/// The call of `fixture` as it is once its first attempt timed out and a retry dispatched the second, which a
/// responder of the same Session claimed: the first is stopping and no longer current, the second is live.
/// `retries` is how many retries the call has scheduled.
async fn after_a_timeout_and_a_retry(fixture: &Fixture, retries: u32) -> AttemptRef {
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers")
        .expect("the call exists");
    let second_number = AttemptNumber::try_from(2).expect("attempt 2 is a number");
    let branch = &mut record.branches[0];
    let mut first = branch.attempts[0].clone();
    first.stopping = Some(ostrel_backend::types::StoppingMark {
        reason: "ATTEMPT_TIMEOUT".to_owned(),
        since: first.claimed_at,
    });
    let second = AttemptRecord {
        redelivered: false,
        client_id: "client-a".to_owned(),
        attempt: second_number,
        stopping: None,
        ..first.clone()
    };
    branch.attempts = vec![first, second];
    branch.current_attempt = second_number;
    branch.retries = retries;
    fixture.backend.set_record(fixture.call_id, record);
    AttemptRef {
        attempt: second_number,
        ..fixture.attempt.clone()
    }
}

fn accepted_final(fixture: &Fixture) -> CompleteReply {
    CompleteReply::Answer(Box::new(Completion::Accepted {
        is_final: true,
        moved: ostrel_backend::types::Moved {
            made: Made::New,
            call: ostrel_backend::types::CallMove {
                sampled: false,
                trace_id: None,
                led_to: ostrel_backend::types::LedTo::Nothing,
                op: CREATE.parse().expect("the test op id is valid"),
                exchange_pattern: ExchangePattern::RequestResponse,
                admitted_at: Ts::UNIX_EPOCH,
                left: CallState::Running,
                entered: CallState::Completed,
                outcome: Some(Outcome {
                    call_id: fixture.call_id.to_string(),
                    ..Outcome::default()
                }),
            },
            attempts: Vec::new(),
        },
    }))
}

async fn complete_second(
    fixture: &Fixture,
    second: &AttemptRef,
    reported: ReportedResult,
) -> Result<(), ResultRefused> {
    complete_attempt(
        &fixture.backend,
        &fixture.latest,
        &fixture.session,
        second,
        reported,
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await
}

fn sent_with(fixture: &Fixture, attempt: &AttemptRef) -> Vec<Next> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Complete {
                attempt: sent_for,
                next,
                ..
            } = call
                && sent_for == *attempt
            {
                Some(next)
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test]
async fn a_response_of_the_retry_that_answers_first_is_completed_final_and_asks_the_backend_nothing_else()
 {
    let fixture = fixture_of(retrying_call(
        3,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    let second = after_a_timeout_and_a_retry(&fixture, 1).await;
    fixture.backend.script_completes([accepted_final(&fixture)]);

    let accepted = complete_second(&fixture, &second, ReportedResult::Response(Vec::new())).await;

    assert_eq!(accepted, Ok(()));
    let calls = fixture.backend.take_calls();
    assert_eq!(
        calls
            .iter()
            .filter_map(|call| {
                if let FakeCall::Complete { attempt, next, .. } = call {
                    Some((attempt.clone(), next.clone()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>(),
        vec![(second.clone(), Next::Final)]
    );
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::Resolve(_))),
        "nothing is resolved for the stopping first attempt: {calls:?}"
    );
}

#[tokio::test]
async fn a_failure_of_the_retry_with_attempts_left_is_retried_again_while_the_first_attempt_stops()
{
    let fixture = fixture_of(retrying_call(
        3,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    let second = after_a_timeout_and_a_retry(&fixture, 1).await;
    let retry_at =
        Ts::try_from(fixture.backend.now_micros() + 2_000_000).expect("the test instant is valid");
    fixture.backend.script_completes([accepted_final(&fixture)]);

    complete_second(
        &fixture,
        &second,
        ReportedResult::Failure {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
        },
    )
    .await
    .expect("the failure is recorded");

    assert_eq!(sent_with(&fixture, &second), vec![Next::RetryAt(retry_at)]);
}

#[tokio::test]
async fn a_failure_of_the_last_attempt_is_final_for_its_attempt_and_the_call_waits_for_the_stopping_one()
 {
    let fixture = fixture_of(retrying_call(
        3,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    let second = after_a_timeout_and_a_retry(&fixture, 2).await;
    fixture.backend.script_completes([accepted_final(&fixture)]);

    complete_second(
        &fixture,
        &second,
        ReportedResult::Failure {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
        },
    )
    .await
    .expect("the failure is recorded");

    assert_eq!(sent_with(&fixture, &second), vec![Next::Final]);
}

#[tokio::test]
async fn a_failure_of_an_attempt_that_is_no_longer_the_current_one_is_final_for_it_while_the_retry_is_live()
 {
    let fixture = fixture_of(retrying_call(
        3,
        Delivery::AtLeastOnce,
        &[RetryOn::ResponderFailed],
    ))
    .await;
    after_a_timeout_and_a_retry(&fixture, 1).await;
    fixture.backend.script_completes([accepted_final(&fixture)]);

    complete(
        &fixture,
        ReportedResult::Failure {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
        },
    )
    .await
    .expect("the failure is recorded");

    assert_eq!(sent_with(&fixture, &fixture.attempt), vec![Next::Final]);
}

mod holding_a_branchs_attempt {
    use super::*;

    async fn record_with_two_branches(fixture: &Fixture) -> CallRecord {
        let mut record = fixture
            .backend
            .call(&fixture.call_id)
            .await
            .expect("the record is read")
            .expect("the call exists");
        let claimed = record.branches[0].clone();
        record.branches = ["east", "west"]
            .into_iter()
            .map(|name| BranchRecord {
                scheduled_retries: Vec::new(),
                branch: Branch::Group(name.parse().expect("the test group name is valid")),
                attempts: if name == "east" {
                    claimed.attempts.clone()
                } else {
                    Vec::new()
                },
                ..claimed.clone()
            })
            .collect();
        record
    }

    fn of_branch(fixture: &Fixture, name: &str) -> AttemptRef {
        AttemptRef {
            call_id: fixture.call_id,
            branch: Branch::Group(name.parse().expect("the test group name is valid")),
            attempt: AttemptNumber::FIRST,
        }
    }

    #[tokio::test]
    async fn a_session_holds_the_attempt_of_the_branch_it_claimed() {
        let fixture = fixture().await;
        let record = record_with_two_branches(&fixture).await;

        assert!(holds_attempt(
            &record,
            &fixture.session,
            &of_branch(&fixture, "east")
        ));
    }

    #[tokio::test]
    async fn a_session_does_not_hold_the_attempt_of_a_branch_it_never_claimed() {
        let fixture = fixture().await;
        let record = record_with_two_branches(&fixture).await;

        assert!(!holds_attempt(
            &record,
            &fixture.session,
            &of_branch(&fixture, "west")
        ));
    }

    #[tokio::test]
    async fn another_session_does_not_hold_the_attempt_of_a_branch() {
        let fixture = fixture().await;
        let record = record_with_two_branches(&fixture).await;

        assert!(!holds_attempt(
            &record,
            &session("session-2"),
            &of_branch(&fixture, "east")
        ));
    }

    #[tokio::test]
    async fn a_unicast_attempt_is_not_held_in_a_record_of_group_branches() {
        let fixture = fixture().await;
        let record = record_with_two_branches(&fixture).await;

        assert!(!holds_attempt(&record, &fixture.session, &fixture.attempt));
    }
}

fn retries_a_failure_of_two_attempts(policy: &mut PolicySnapshot) {
    policy.delivery = Delivery::AtLeastOnce.into();
    policy.retry = Some(policy_snapshot::Retry {
        max_attempts: 2,
        backoff: Some(policy_snapshot::Backoff {
            initial_ms: 1000,
            multiplier: 2.0,
            max_ms: 30_000,
            jitter: Jitter::None.into(),
        }),
        retry_on: vec![i32::from(RetryOn::ResponderFailed)],
        prefer_different_responder: false,
    });
}

fn a_failure() -> ReportedResult {
    ReportedResult::Failure {
        detail: "the handler threw".to_owned(),
        detail_code: String::new(),
    }
}

#[tokio::test]
async fn a_failure_reported_for_one_branch_is_retried_for_that_branch_alone() {
    let fleet =
        BroadcastFixture::running(CallSettings::default(), retries_a_failure_of_two_attempts).await;
    let attempt = fleet.attempt("eu", 1);
    let retry_at =
        Ts::try_from(fleet.backend.now_micros() + 1_000_000).expect("the test instant is valid");

    let accepted = complete_attempt(
        &fleet.backend,
        &fleet.latest,
        &BroadcastFixture::session("eu"),
        &attempt,
        a_failure(),
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await;

    assert_eq!(accepted, Ok(()));
    assert!(
        fleet.backend.take_calls().iter().any(|call| matches!(
            call,
            FakeCall::Complete { attempt: sent, next, .. }
                if *sent == attempt && *next == Next::RetryAt(retry_at)
        )),
        "the continuation names the branch"
    );
    assert_eq!(
        fleet.standing("eu").await,
        (CallState::Backoff, 2, 1, 0, false)
    );
    assert_eq!(fleet.standing("us").await, UNTOUCHED_BRANCH);
}

#[tokio::test]
async fn a_failure_reported_for_one_branch_that_the_policy_does_not_retry_ends_that_branch_alone() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    let attempt = fleet.attempt("us", 1);

    let accepted = complete_attempt(
        &fleet.backend,
        &fleet.latest,
        &BroadcastFixture::session("us"),
        &attempt,
        a_failure(),
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await;

    assert_eq!(accepted, Ok(()));
    assert!(fleet.backend.take_calls().iter().any(|call| matches!(
        call,
        FakeCall::Complete { attempt: sent, next, .. }
            if *sent == attempt && *next == Next::Final
    )));
    let us = fleet.branch("us").await;
    assert_eq!(
        (
            us.state,
            us.outcome.map(|outcome| (outcome.code, outcome.attempts))
        ),
        (
            CallState::Completed,
            Some((i32::from(OutcomeCode::ResponderFailed), 1))
        )
    );
    assert_eq!(fleet.standing("eu").await, UNTOUCHED_BRANCH);
    assert_eq!(fleet.record().await.state, CallState::Running);
}

#[tokio::test]
async fn a_result_reported_by_the_session_of_another_branch_is_refused_and_changes_nothing() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;

    let refused = complete_attempt(
        &fleet.backend,
        &fleet.latest,
        &BroadcastFixture::session("us"),
        &fleet.attempt("eu", 1),
        a_failure(),
        &BackoffDraw::UNIFORM,
        &RetryTimers::disconnected(),
        &PayloadSeal::disabled(),
    )
    .await;

    assert_eq!(refused, Err(ResultRefused::UnknownAttempt));
    assert_eq!(fleet.standing("eu").await, UNTOUCHED_BRANCH);
    assert_eq!(fleet.standing("us").await, UNTOUCHED_BRANCH);
}

mod arming {
    use super::*;
    use crate::dispatch::retry_timers::{ArmedRetry, RetryTimerQueue, retry_timers};

    async fn retryable_failure(
        fixture: &Fixture,
        retries: &RetryTimers,
    ) -> Result<(), ResultRefused> {
        complete_attempt(
            &fixture.backend,
            &fixture.latest,
            &fixture.session,
            &fixture.attempt,
            ReportedResult::AppError {
                r#type: OUT_OF_STOCK.to_owned(),
                payload: encoded(OUT_OF_STOCK, "sku", "A-1"),
                retryable: true,
                message: String::new(),
            },
            &BackoffDraw::UNIFORM,
            retries,
            &PayloadSeal::disabled(),
        )
        .await
    }

    async fn retrying() -> Fixture {
        fixture_of(retrying_call(
            3,
            Delivery::AtMostOnce,
            &[RetryOn::AppErrorRetryable],
        ))
        .await
    }

    async fn the_retry_of(fixture: &Fixture, at: Ts) -> ArmedRetry {
        ArmedRetry {
            call_id: fixture.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(2)
                .expect("the retry of the first attempt is the second"),
            at,
            trace: Some(
                crate::test_support::trace_of_the_sample_call(&fixture.backend, fixture.call_id)
                    .await,
            ),
        }
    }

    fn timers() -> (RetryTimers, RetryTimerQueue) {
        retry_timers()
    }

    #[tokio::test]
    async fn a_result_the_backend_accepted_with_a_retry_arms_the_timer_of_its_branch() {
        let fixture = retrying().await;
        let Next::RetryAt(retry_at) = retry_one_second_from_now(&fixture) else {
            unreachable!("the helper names a retry");
        };
        let (retries, mut queue) = timers();

        let accepted = retryable_failure(&fixture, &retries).await;

        assert_eq!(accepted, Ok(()));
        assert_eq!(
            queue.armed_so_far(),
            vec![the_retry_of(&fixture, retry_at).await]
        );
    }

    #[tokio::test]
    async fn a_result_sent_again_arms_no_second_timer() {
        let fixture = retrying().await;
        let (retries, mut queue) = timers();
        retryable_failure(&fixture, &retries)
            .await
            .expect("the first result is accepted");
        assert_eq!(
            queue.armed_so_far().len(),
            1,
            "the first one armed its timer"
        );

        let replayed = retryable_failure(&fixture, &retries).await;

        assert_eq!(replayed, Ok(()));
        assert_eq!(queue.armed_so_far(), Vec::new());
    }

    #[tokio::test]
    async fn a_result_the_backend_refused_arms_nothing() {
        let fixture = retrying().await;
        fixture
            .backend
            .script_completes([CompleteReply::Answer(Box::new(
                Completion::AlreadyCompleted,
            ))]);
        let (retries, mut queue) = timers();

        let refused = retryable_failure(&fixture, &retries).await;

        assert_eq!(refused, Err(ResultRefused::AlreadyCompleted));
        assert_eq!(queue.armed_so_far(), Vec::new());
    }

    #[tokio::test]
    async fn a_result_the_backend_never_executed_arms_nothing() {
        let fixture = retrying().await;
        fixture
            .backend
            .script_completes([CompleteReply::NotExecuted]);
        let (retries, mut queue) = timers();

        let failed = retryable_failure(&fixture, &retries).await;

        assert!(
            matches!(
                failed,
                Err(ResultRefused::Backend(BackendError::NotExecuted { .. }))
            ),
            "{failed:?}"
        );
        assert_eq!(queue.armed_so_far(), Vec::new());
    }

    #[tokio::test]
    async fn a_result_that_ends_its_call_arms_nothing() {
        let fixture = retrying().await;
        let (retries, mut queue) = timers();

        let accepted = complete_attempt(
            &fixture.backend,
            &fixture.latest,
            &fixture.session,
            &fixture.attempt,
            ReportedResult::Response(encoded(ORDER, "id", "o-1")),
            &BackoffDraw::UNIFORM,
            &retries,
            &PayloadSeal::disabled(),
        )
        .await;

        assert_eq!(accepted, Ok(()));
        assert_eq!(queue.armed_so_far(), Vec::new());
    }
}

const CALLERS_TRACEPARENT: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
const RESPONSE_LINE: &str = "the response payload of a call";
const ERROR_LINE: &str = "the declared error payload of a call";

fn logging_payloads(log_payloads: bool) -> NewCall {
    let mut call = new_call(1, 1024);
    call.record
        .policy
        .as_mut()
        .expect("the test call has a policy")
        .log_payloads = log_payloads;
    call.record.trace = Some(ostrel_gateway_proto::ostrel::gateway::v1::TraceContext {
        traceparent: CALLERS_TRACEPARENT.to_owned(),
        ..Default::default()
    });
    call
}

#[tokio::test(flavor = "current_thread")]
async fn a_response_of_an_op_that_logs_payloads_is_written_as_json_in_the_context_of_its_attempt() {
    let (logs, _guard) = crate::test_support::logging();
    let fixture = fixture_of(logging_payloads(true)).await;

    complete(
        &fixture,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
    )
    .await
    .expect("the result is recorded");

    let lines = logs.lines_with(RESPONSE_LINE);
    assert_eq!(lines.len(), 1, "{lines:?}");
    for expected in [
        "DEBUG".to_owned(),
        format!("call_id={}", fixture.call_id),
        format!("op={CREATE}"),
        "attempt=1".to_owned(),
        "trace_id=4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
        "span_id=0000000000000001".to_owned(),
        r#"json={"id":"o-1"}"#.to_owned(),
    ] {
        assert!(
            lines[0].contains(&expected),
            "{expected} is not in {}",
            lines[0]
        );
    }
    assert_eq!(logs.lines_with(ERROR_LINE), Vec::<String>::new());
}

#[tokio::test(flavor = "current_thread")]
async fn a_declared_error_payload_is_a_response_payload_line_of_its_own() {
    let (logs, _guard) = crate::test_support::logging();
    let fixture = fixture_of(logging_payloads(true)).await;

    complete(
        &fixture,
        ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload: encoded(OUT_OF_STOCK, "sku", "A-1"),
            retryable: false,
            message: "no stock left".to_owned(),
        },
    )
    .await
    .expect("the result is recorded");

    let lines = logs.lines_with(ERROR_LINE);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(r#"json={"sku":"A-1"}"#), "{}", lines[0]);
    assert_eq!(logs.lines_with(RESPONSE_LINE), Vec::<String>::new());
}

#[tokio::test(flavor = "current_thread")]
async fn a_payload_that_does_not_decode_is_written_as_its_size_and_not_as_its_bytes() {
    let (logs, _guard) = crate::test_support::logging();
    let fixture = fixture_of(logging_payloads(true)).await;

    complete(&fixture, ReportedResult::Response(vec![0xff, 0xff, 0xff]))
        .await
        .expect("the result is recorded");

    let lines = logs.lines_with(RESPONSE_LINE);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("json=[a payload of 3 bytes that does not decode]"),
        "{}",
        lines[0]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn an_op_without_the_flag_writes_no_payload_line_of_a_result() {
    let (logs, _guard) = crate::test_support::logging();
    let fixture = fixture_of(logging_payloads(false)).await;

    complete(
        &fixture,
        ReportedResult::Response(encoded(ORDER, "id", "o-1")),
    )
    .await
    .expect("the result is recorded");

    assert_eq!(logs.lines_with(RESPONSE_LINE), Vec::<String>::new());
    assert_eq!(logs.lines_with(ERROR_LINE), Vec::<String>::new());
}

#[tokio::test(flavor = "current_thread")]
async fn a_failure_has_no_payload_to_write() {
    let (logs, _guard) = crate::test_support::logging();
    let fixture = fixture_of(logging_payloads(true)).await;

    complete(
        &fixture,
        ReportedResult::Failure {
            detail: "handler crashed".to_owned(),
            detail_code: String::new(),
        },
    )
    .await
    .expect("the result is recorded");

    assert_eq!(logs.lines_with(RESPONSE_LINE), Vec::<String>::new());
    assert_eq!(logs.lines_with(ERROR_LINE), Vec::<String>::new());
}

#[tokio::test(flavor = "current_thread")]
async fn a_result_the_backend_refused_is_not_written() {
    for scripted in [
        CompleteReply::NotExecuted,
        CompleteReply::Answer(Box::new(Completion::Gone)),
    ] {
        let (logs, _guard) = crate::test_support::logging();
        let fixture = fixture_of(logging_payloads(true)).await;
        fixture.backend.script_completes(vec![scripted]);

        let refused = complete(
            &fixture,
            ReportedResult::Response(encoded(ORDER, "id", "o-1")),
        )
        .await;

        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(logs.lines_with(RESPONSE_LINE), Vec::<String>::new());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_result_sent_again_after_it_was_recorded_is_written_once() {
    let (logs, _guard) = crate::test_support::logging();
    let fixture = fixture_of(logging_payloads(true)).await;
    let response = ReportedResult::Response(encoded(ORDER, "id", "o-1"));
    complete(&fixture, response.clone())
        .await
        .expect("the result is recorded");

    let again = complete(&fixture, response).await;

    assert_eq!(again, Ok(()), "the Backend accepts an exact replay");
    assert_eq!(logs.lines_with(RESPONSE_LINE).len(), 1);
}

mod sealed_results {
    use bytes::Bytes;
    use ostrel_crypto::{ProviderError, Purpose};

    use super::*;
    use crate::payload_seal::Place;
    use crate::test_seal::{SealRig, seal_rig};

    const KEY_UNAVAILABLE: &str = "KEY_UNAVAILABLE";

    async fn encrypting_fixture() -> Fixture {
        let mut call = new_call(1, 1024);
        call.record
            .policy
            .as_mut()
            .expect("the test call has a policy")
            .encrypt_payloads = true;
        fixture_of(call).await
    }

    async fn complete_sealing(
        fixture: &Fixture,
        rig: &SealRig,
        reported: ReportedResult,
    ) -> Result<(), ResultRefused> {
        complete_attempt(
            &fixture.backend,
            &fixture.latest,
            &fixture.session,
            &fixture.attempt,
            reported,
            &BackoffDraw::UNIFORM,
            &RetryTimers::disconnected(),
            &rig.seal,
        )
        .await
    }

    async fn opened(
        rig: &SealRig,
        fixture: &Fixture,
        purpose: Purpose,
        stored: Vec<u8>,
    ) -> Result<Bytes, SealFailure> {
        let call_id = fixture.call_id.to_string();
        let place = Place {
            call_id: &call_id,
            op_id: CREATE,
            tenant: "",
            purpose,
            seq: 0,
        };
        rig.seal.open(true, &place, Bytes::from(stored)).await
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[tokio::test]
    async fn a_response_of_a_call_that_encrypts_is_recorded_as_an_envelope_of_its_call() {
        let rig = seal_rig();
        let fixture = encrypting_fixture().await;
        let response = encoded(ORDER, "id", "marker-response-o-1");

        let accepted =
            complete_sealing(&fixture, &rig, ReportedResult::Response(response.clone())).await;

        assert_eq!(accepted, Ok(()));
        let stored = fixture
            .backend
            .result(&fixture.call_id)
            .await
            .expect("the Backend answers")
            .expect("the call kept its result");
        assert!(!contains(&stored.payload, b"marker-response-o-1"));
        assert_eq!(
            opened(&rig, &fixture, Purpose::Result, stored.payload)
                .await
                .expect("the stored response is the call's envelope")
                .to_vec(),
            response
        );
        assert_eq!(rig.provider.asked(), 1);
    }

    #[tokio::test]
    async fn a_response_of_a_call_that_does_not_encrypt_is_recorded_as_reported_and_asks_for_no_key()
     {
        let rig = seal_rig();
        let fixture = fixture().await;
        let response = encoded(ORDER, "id", "o-1");

        complete_sealing(&fixture, &rig, ReportedResult::Response(response.clone()))
            .await
            .expect("the result is recorded");

        let stored = fixture
            .backend
            .result(&fixture.call_id)
            .await
            .expect("the Backend answers")
            .expect("the call kept its result");
        assert_eq!(stored.payload, response);
        assert_eq!(rig.provider.asked(), 0);
    }

    #[tokio::test]
    async fn only_the_payload_of_a_declared_error_is_sealed() {
        let rig = seal_rig();
        let fixture = encrypting_fixture().await;
        let payload = encoded(OUT_OF_STOCK, "sku", "marker-sku-A-1");

        complete_sealing(
            &fixture,
            &rig,
            ReportedResult::AppError {
                r#type: OUT_OF_STOCK.to_owned(),
                payload: payload.clone(),
                retryable: false,
                message: "no stock left".to_owned(),
            },
        )
        .await
        .expect("the result is recorded");

        let stored = fixture
            .backend
            .result(&fixture.call_id)
            .await
            .expect("the Backend answers")
            .expect("the call kept its result");
        let error = stored
            .outcome
            .expect("the result has an outcome")
            .app_error
            .expect("the outcome carries the declared error");
        assert_eq!(error.r#type, OUT_OF_STOCK);
        assert!(!error.retryable);
        assert_eq!(error.message, "no stock left");
        assert!(!contains(&error.payload, b"marker-sku-A-1"));
        assert_eq!(
            opened(&rig, &fixture, Purpose::AppError, error.payload)
                .await
                .expect("the stored payload is the call's envelope")
                .to_vec(),
            payload
        );
    }

    #[tokio::test]
    async fn a_failure_and_a_cancel_acknowledgement_carry_no_payload_and_ask_for_no_key() {
        let rig = seal_rig();
        let fixture = encrypting_fixture().await;

        complete_sealing(
            &fixture,
            &rig,
            ReportedResult::Failure {
                detail: "the handler threw".to_owned(),
                detail_code: "HANDLER_THREW".to_owned(),
            },
        )
        .await
        .expect("the failure is recorded");

        assert_eq!(rig.provider.asked(), 0);
        assert_eq!(
            outcome_of(&fixture).map(|outcome| outcome.detail),
            Some("the handler threw".to_owned())
        );
    }

    #[tokio::test]
    async fn a_key_the_provider_refuses_ends_the_reporting_attempt_and_its_call_internal_key_unavailable()
     {
        let rig = seal_rig();
        let fixture = encrypting_fixture().await;
        rig.provider.fail_next([ProviderError::Refused {
            reason: "the key is disabled".to_owned(),
        }]);

        let accepted = complete_sealing(
            &fixture,
            &rig,
            ReportedResult::Response(encoded(ORDER, "id", "marker-response-o-1")),
        )
        .await;

        assert_eq!(accepted, Ok(()));
        let ended: Vec<Resolve> = fixture
            .backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                let FakeCall::Resolve(resolve) = call else {
                    return None;
                };
                Some(resolve)
            })
            .collect();
        assert_eq!(
            ended,
            vec![Resolve {
                reason: ResolveReason::Fail {
                    outcome: Outcome {
                        code: OutcomeCode::Internal.into(),
                        detail: "the key for the call's payloads is unavailable".to_owned(),
                        detail_code: KEY_UNAVAILABLE.to_owned(),
                        executed: Executed::Yes.into(),
                        ..Outcome::default()
                    },
                },
                target: ResolveTarget::Attempt(fixture.attempt.clone()),
                next: Next::Final,
            }]
        );
        assert_eq!(rig.provider.asked(), 1, "a refusal is not asked again");
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed),
            "the call ended with its attempt, not at the attempt's lease"
        );
        let stored = fixture
            .backend
            .result(&fixture.call_id)
            .await
            .expect("the Backend answers")
            .expect("the ended call kept its outcome");
        assert_eq!(stored.payload, Vec::<u8>::new(), "no response was recorded");
        assert_eq!(
            stored.outcome.map(|outcome| outcome.detail_code),
            Some(KEY_UNAVAILABLE.to_owned())
        );
    }

    #[tokio::test]
    async fn a_key_the_provider_cannot_reach_records_nothing_and_asks_the_responder_to_deliver_again()
     {
        let rig = seal_rig();
        let fixture = encrypting_fixture().await;
        let response = encoded(ORDER, "id", "marker-response-o-1");
        rig.provider.fail_next([ProviderError::Unavailable {
            reason: "throttled".to_owned(),
        }]);

        let refused = complete_sealing(&fixture, &rig, ReportedResult::Response(response.clone()))
            .await
            .expect_err("the result cannot be recorded yet");

        assert_eq!(refused.ack(), ResultAck::DELIVER_AGAIN);
        assert_eq!(outcome_of(&fixture), None, "the attempt is still running");

        complete_sealing(&fixture, &rig, ReportedResult::Response(response.clone()))
            .await
            .expect("the result delivered again is recorded");
        let stored = fixture
            .backend
            .result(&fixture.call_id)
            .await
            .expect("the Backend answers")
            .expect("the call kept its result");
        assert_eq!(
            opened(&rig, &fixture, Purpose::Result, stored.payload)
                .await
                .expect("the stored response is the call's envelope")
                .to_vec(),
            response
        );
    }

    use crate::protected_fields::{Observed, Via, findings};

    /// Every byte an adapter is handed to keep what `fixture`'s call answered.
    async fn kept_for(fixture: &Fixture) -> Vec<u8> {
        let stored = fixture
            .backend
            .result(&fixture.call_id)
            .await
            .expect("the Backend answers")
            .expect("the call kept its result");
        let mut bytes = stored.payload;
        bytes.extend(stored.outcome.expect("an outcome").encode_to_vec());
        bytes
    }

    async fn answered(fixture: &Fixture, rig: &SealRig, reported: ReportedResult) -> Vec<u8> {
        complete_sealing(fixture, rig, reported)
            .await
            .expect("the result is recorded");
        kept_for(fixture).await
    }

    #[tokio::test]
    async fn no_field_a_result_writes_reaches_an_adapter_in_the_clear_with_encryption_on() {
        let rig = seal_rig();
        let response = encoded(ORDER, "id", "marker-response-o-1");
        let payload = encoded(OUT_OF_STOCK, "sku", "marker-sku-A-1");
        let reported_response = ReportedResult::Response(response.clone());
        let reported_error = || ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload: payload.clone(),
            retryable: false,
            message: "no stock left".to_owned(),
        };
        let unsealed_response = answered(&fixture().await, &rig, reported_response.clone()).await;
        let sealed_response = answered(&encrypting_fixture().await, &rig, reported_response).await;
        let unsealed_error = answered(&fixture().await, &rig, reported_error()).await;
        let sealed_error = answered(&encrypting_fixture().await, &rig, reported_error()).await;

        let seen = [
            ("result", &response, &unsealed_response, &sealed_response),
            (
                "cached dedup result",
                &response,
                &unsealed_response,
                &sealed_response,
            ),
            (
                "app error payload",
                &payload,
                &unsealed_error,
                &sealed_error,
            ),
            (
                "cached dedup error",
                &payload,
                &unsealed_error,
                &sealed_error,
            ),
        ]
        .map(|(field, plain, unsealed_run, sealed_run)| Observed {
            field,
            plain: plain.clone(),
            unsealed_run: unsealed_run.clone(),
            sealed_run: sealed_run.clone(),
        });

        assert_eq!(findings(Via::Completion, &seen), Vec::<String>::new());
    }
}

#[tokio::test]
async fn a_call_ended_for_want_of_a_key_that_the_backend_found_moved_on_is_a_result_not_recorded() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_resolves([crate::test_backend::TransitionReply::Stale]);

    let ended = end_call_without_key(&fixture.backend, &fixture.attempt).await;

    assert!(
        matches!(ended, Err(ResultRefused::UnknownAttempt)),
        "the attempt is over, as for any result the Backend says has nowhere to go: {ended:?}"
    );
}

#[tokio::test]
async fn a_call_ended_for_want_of_a_key_is_a_result_recorded_when_the_backend_applied_it() {
    let fixture = fixture().await;

    let ended = end_call_without_key(&fixture.backend, &fixture.attempt).await;

    assert!(ended.is_ok(), "{ended:?}");
}
