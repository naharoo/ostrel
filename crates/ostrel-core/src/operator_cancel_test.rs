use ostrel_backend::BackendError;
use ostrel_backend::types::{CallSelector, CancelRequest};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::test_backend::{FailingMethod, FakeCall};
use crate::test_support::{CALLING_CLIENT, CallFixture, CallSettings};

const OPERATOR: &str = "olga";
const MAINTENANCE: &str = "the orders contract is being replaced";

fn reason() -> CancelReason {
    CancelReason::try_from(MAINTENANCE).expect("the test reason is short enough")
}

fn requested(call_id: CallId) -> FakeCall {
    FakeCall::Cancel {
        selector: CallSelector::CallId(call_id),
        request: CancelRequest {
            reason: MAINTENANCE.to_owned(),
            by: OPERATOR.to_owned(),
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

async fn cancel(fixture: &CallFixture) -> Result<CancelResult, BackendError> {
    OperatorCancels::new(&fixture.backend)
        .cancel(fixture.call_id, OPERATOR, &reason())
        .await
}

#[tokio::test]
async fn an_operator_cancels_a_call_without_any_rule_reading_it_first() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;

    let result = cancel(&fixture).await.expect("the cancel ends the call");

    assert!(
        matches!(&result, CancelResult::Finished { call_id, outcome, .. } if *call_id == fixture.call_id && *outcome == cancelled(fixture.call_id, Executed::No, 0)),
        "{result:?}"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![requested(fixture.call_id)],
        "the call is neither read nor judged by a rule: the operator's cancel is the only Backend call"
    );
}

#[tokio::test]
async fn the_operator_is_not_the_client_that_made_the_call_and_that_does_not_matter() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    assert_ne!(OPERATOR, CALLING_CLIENT);

    cancel(&fixture).await.expect("the cancel ends the call");

    assert_eq!(
        fixture.record().await.cancel.map(|mark| mark.by),
        Some(OPERATOR.to_owned()),
        "the record names the operator, not the client that made the call"
    );
    assert_eq!(
        fixture
            .backend
            .outcome_of(&fixture.call_id)
            .map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::Cancelled))
    );
}

#[tokio::test]
async fn cancelling_a_running_call_records_who_asked_and_why() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    let result = cancel(&fixture)
        .await
        .expect("the cancel stops the attempt");

    assert!(
        matches!(result, CancelResult::Stopping { call_id, .. } if call_id == fixture.call_id),
        "{result:?}"
    );
    let mark = fixture
        .record()
        .await
        .cancel
        .expect("the record carries the cancel");
    assert_eq!(mark.by, OPERATOR);
    assert_eq!(mark.reason, MAINTENANCE);
}

#[tokio::test]
async fn cancelling_a_finished_call_answers_its_final_outcome_and_changes_nothing() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    cancel(&fixture)
        .await
        .expect("the first cancel ends the call");
    let before = fixture.record().await;

    let again = cancel(&fixture)
        .await
        .expect("the second cancel is a replay");

    assert!(
        matches!(&again, CancelResult::Finished { outcome, .. } if *outcome == cancelled(fixture.call_id, Executed::No, 0)),
        "{again:?}"
    );
    assert_eq!(fixture.record().await, before);
}

#[tokio::test]
async fn a_call_nobody_holds_is_not_found() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let unknown: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01".parse().unwrap();

    let result = OperatorCancels::new(&fixture.backend)
        .cancel(unknown, OPERATOR, &reason())
        .await
        .expect("an unknown call is an answer, not a failure");

    assert_eq!(result, CancelResult::NotFound);
}

#[tokio::test]
async fn a_backend_that_did_not_take_the_cancel_fails_it() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    fixture.backend.fail(FailingMethod::Cancel, 1);

    let error = cancel(&fixture)
        .await
        .expect_err("the Backend did not answer");

    assert!(
        matches!(error, BackendError::NotExecuted { .. }),
        "{error:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(ostrel_backend::types::CallState::Admitted)
    );
}
