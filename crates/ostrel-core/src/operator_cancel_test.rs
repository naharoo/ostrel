use std::sync::atomic::AtomicU64;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{CallFilter, CallSelector, CallState, CancelRequest, StateFilter};
use ostrel_proto::identifiers::{CallId, OpId};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::test_backend::{FailingMethod, FakeCall};
use crate::test_support::{CALL_TRACE_ID, CALLING_CLIENT, CREATE, CallFixture, CallSettings};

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
async fn the_trace_of_a_call_is_the_one_its_record_keeps_and_empty_for_a_call_nobody_holds() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    let cancels = OperatorCancels::new(&fixture.backend);

    assert_eq!(cancels.trace_id_of(fixture.call_id).await, CALL_TRACE_ID);
    assert_eq!(cancels.trace_id_of(CallId::generate()).await, "");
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
        Some(CallState::Admitted)
    );
}

mod bulk {
    use super::*;

    const OTHER: &str = "acme.orders.v1.Orders/Other";
    const YIELDS_BEFORE_GIVING_UP: u32 = 10_000;

    fn of_op(text: &str) -> CallFilter {
        CallFilter {
            op: Some(text.parse::<OpId>().unwrap()),
            ..CallFilter::default()
        }
    }

    async fn cancel_matching(fixture: &CallFixture, filter: CallFilter) -> BulkCancel {
        OperatorCancels::new(&fixture.backend)
            .cancel_matching(filter, OPERATOR, &reason(), &AtomicU64::new(0))
            .await
    }

    #[tokio::test]
    async fn the_calls_the_filter_matches_are_cancelled_and_counted_and_no_other() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        let second = fixture.admit_call_of(CREATE).await;
        let other = fixture.admit_call_of(OTHER).await;

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, 2);
        assert!(done.failure.is_none(), "{:?}", done.failure);
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
        assert_eq!(
            fixture.backend.state_of(&second),
            Some(CallState::Completed)
        );
        assert_eq!(fixture.backend.state_of(&other), Some(CallState::Admitted));
    }

    #[tokio::test]
    async fn the_listing_asks_for_the_calls_still_in_progress_unless_the_filter_names_a_state() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        fixture.backend.take_calls();

        cancel_matching(&fixture, of_op(CREATE)).await;
        let asked = fixture.backend.take_calls();

        assert!(
            asked.contains(&FakeCall::Calls(CallFilter {
                state: Some(StateFilter::NonTerminal),
                ..of_op(CREATE)
            })),
            "{asked:?}"
        );
    }

    #[tokio::test]
    async fn a_call_the_operator_already_cancelled_and_is_stopping_is_looked_at_and_not_counted() {
        let fixture = CallFixture::running(CallSettings::default()).await;
        cancel(&fixture)
            .await
            .expect("the first cancel stops the attempt");

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, 0, "this cancel made nothing new");
        assert!(done.failure.is_none());
    }

    #[tokio::test]
    async fn a_finished_call_the_filter_names_is_looked_at_and_not_counted() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        cancel(&fixture)
            .await
            .expect("the first cancel ends the call");
        let filter = CallFilter {
            state: Some(StateFilter::Is(CallState::Completed)),
            ..of_op(CREATE)
        };
        fixture.backend.take_calls();

        let done = cancel_matching(&fixture, filter.clone()).await;
        let asked = fixture.backend.take_calls();

        assert_eq!(
            done.cancelled, 0,
            "one call was matched and none was cancelled"
        );
        assert!(done.failure.is_none());
        assert!(asked.contains(&FakeCall::Calls(filter)), "{asked:?}");
        assert!(
            asked.contains(&requested(fixture.call_id)),
            "the finished call was looked at and sent a cancel: {asked:?}"
        );
    }

    #[tokio::test]
    async fn a_call_admitted_at_the_instant_the_bulk_began_is_the_bulks_call() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, 1);
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
    }

    #[tokio::test]
    async fn every_page_of_the_listing_is_cancelled() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        let mut ids = vec![fixture.call_id];
        for _ in 0..204 {
            ids.push(fixture.admit_call_of(CREATE).await);
        }

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, 205);
        let completed = ids
            .iter()
            .filter(|id| fixture.backend.state_of(id) == Some(CallState::Completed))
            .count();
        assert_eq!(completed, 205);
    }

    async fn calls_of_create(fixture: &CallFixture, count: usize) -> Vec<CallId> {
        let mut ids = vec![fixture.call_id];
        for _ in 1..count {
            ids.push(fixture.admit_call_of(CREATE).await);
        }
        ids
    }

    #[tokio::test]
    async fn a_bulk_over_exactly_the_cap_cancels_every_call_and_leaves_none() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        calls_of_create(&fixture, 1_000).await;

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, BULK_CANCEL_CAP);
        assert!(!done.more);
        assert!(done.failure.is_none());
    }

    #[tokio::test]
    async fn a_bulk_over_more_than_the_cap_stops_at_it_and_says_calls_are_left() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        let ids = calls_of_create(&fixture, 1_001).await;

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, BULK_CANCEL_CAP);
        assert!(done.more);
        assert!(done.failure.is_none());
        let completed = ids
            .iter()
            .filter(|id| fixture.backend.state_of(id) == Some(CallState::Completed))
            .count();
        assert_eq!(completed, 1_000);
    }

    #[tokio::test]
    async fn the_cap_counts_the_calls_cancelled_and_not_the_calls_stopping_the_listing_shows_first()
    {
        let fixture = CallFixture::running(CallSettings::default()).await;
        let mut stopping = vec![fixture.call_id];
        for _ in 0..149 {
            let call_id = fixture.admit_call_of(CREATE).await;
            fixture.run_another(call_id).await;
            stopping.push(call_id);
        }
        for call_id in &stopping {
            OperatorCancels::new(&fixture.backend)
                .cancel(*call_id, OPERATOR, &reason())
                .await
                .expect("the first cancel stops the attempt");
        }
        let mut fresh = Vec::new();
        for _ in 0..BULK_CANCEL_CAP {
            fresh.push(fixture.admit_call_of(CREATE).await);
        }

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, BULK_CANCEL_CAP);
        assert!(!done.more);
        assert!(done.failure.is_none());
        let completed = fresh
            .iter()
            .filter(|id| fixture.backend.state_of(id) == Some(CallState::Completed))
            .count();
        assert_eq!(completed, 1_000);
    }

    const LOOKED_AT_CAP: usize = 10_000;

    async fn finished_calls_of_create(fixture: &CallFixture, count: usize) {
        for call_id in calls_of_create(fixture, count).await {
            OperatorCancels::new(&fixture.backend)
                .cancel(call_id, OPERATOR, &reason())
                .await
                .expect("the cancel ends the call");
        }
        fixture.backend.take_calls();
    }

    fn cancels_asked(fixture: &CallFixture) -> usize {
        fixture
            .backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Cancel { .. }))
            .count()
    }

    fn finished_calls() -> CallFilter {
        CallFilter {
            state: Some(StateFilter::Is(CallState::Completed)),
            ..of_op(CREATE)
        }
    }

    #[tokio::test]
    async fn a_bulk_looks_at_no_more_than_the_bound_of_calls_and_says_calls_are_left() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        finished_calls_of_create(&fixture, LOOKED_AT_CAP + 1).await;

        let done = cancel_matching(&fixture, finished_calls()).await;

        assert_eq!(done.cancelled, 0);
        assert!(done.more, "one call of the listing was left unread");
        assert!(done.failure.is_none());
        assert_eq!(cancels_asked(&fixture), LOOKED_AT_CAP);
    }

    #[tokio::test]
    async fn a_bulk_over_exactly_the_bound_of_calls_looked_at_leaves_none() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        finished_calls_of_create(&fixture, LOOKED_AT_CAP).await;

        let done = cancel_matching(&fixture, finished_calls()).await;

        assert_eq!(done.cancelled, 0);
        assert!(!done.more);
        assert!(done.failure.is_none());
        assert_eq!(cancels_asked(&fixture), LOOKED_AT_CAP);
    }

    #[tokio::test]
    async fn a_call_admitted_while_the_bulk_runs_is_not_cancelled() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        fixture.backend.take_calls();
        fixture.backend.hold_calls();
        let mut bulk = std::pin::pin!(cancel_matching(&fixture, of_op(CREATE)));
        let mut listing = false;
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            if listing {
                break;
            }
            tokio::select! {
                biased;
                _ = &mut bulk => panic!("the bulk finished while its listing is held"),
                () = tokio::task::yield_now() => {
                    listing = fixture
                        .backend
                        .take_calls()
                        .iter()
                        .any(|call| matches!(call, FakeCall::Calls(_)));
                }
            }
        }
        assert!(listing, "the bulk asked for its listing");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the clock moves");
        let later = fixture.admit_call_of(CREATE).await;
        fixture.backend.release_calls();

        let done = bulk.await;

        assert_eq!(done.cancelled, 1);
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
        assert_eq!(fixture.backend.state_of(&later), Some(CallState::Admitted));
    }

    #[tokio::test]
    async fn a_backend_that_fails_midway_stops_the_bulk_and_says_how_many_it_had_cancelled() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        fixture.admit_call_of(CREATE).await;
        fixture.admit_call_of(CREATE).await;
        fixture.backend.fail_after(FailingMethod::Cancel, 1, 1);

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, 1);
        assert!(
            matches!(done.failure, Some(BackendError::NotExecuted { .. })),
            "{:?}",
            done.failure
        );
        let cancels = fixture
            .backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Cancel { .. }))
            .count();
        assert_eq!(cancels, 2, "the bulk stops at the cancel that failed");
    }

    #[tokio::test]
    async fn a_listing_the_backend_did_not_answer_cancels_nothing_and_says_so() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        fixture.backend.fail(FailingMethod::Calls, 1);

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, 0);
        assert!(
            matches!(done.failure, Some(BackendError::NotExecuted { .. })),
            "{:?}",
            done.failure
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Admitted)
        );
    }

    #[tokio::test]
    async fn a_backend_whose_time_cannot_be_read_cancels_nothing_and_says_so() {
        let fixture = CallFixture::admitted(CallSettings::default()).await;
        fixture.backend.fail(FailingMethod::Now, 1);

        let done = cancel_matching(&fixture, of_op(CREATE)).await;

        assert_eq!(done.cancelled, 0);
        assert!(
            matches!(done.failure, Some(BackendError::NotExecuted { .. })),
            "{:?}",
            done.failure
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Admitted)
        );
    }
}
