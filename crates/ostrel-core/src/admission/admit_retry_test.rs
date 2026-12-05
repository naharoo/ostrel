use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{Admission, Made, NewCall};
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use tokio::time::Instant;

use super::*;
use crate::test_backend::{AdmitReply, FakeBackend, FakeCall};
use crate::test_support::{backend_clock, op};

const WITHIN: Duration = Duration::from_secs(6);

fn budget() -> AdmitRetryBudget {
    AdmitRetryBudget::new(NonZeroU32::new(3).unwrap(), WITHIN)
}

fn new_call() -> NewCall {
    let call_id = CallId::generate();
    let op = op("acme.orders.v1.Orders/Create");
    NewCall {
        call_id,
        op: op.clone(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_string(),
            contract: "acme.orders.v1".to_owned(),
            revision: 1,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        deadline: Ts::try_from(2_000_000_000_000_000).unwrap(),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
    }
}

fn admits(call: &NewCall, times: usize) -> Vec<FakeCall> {
    vec![FakeCall::Admit(call.clone()); times]
}

#[tokio::test(start_paused = true)]
async fn an_admitted_call_needs_one_try() {
    let backend = FakeBackend::new(backend_clock());
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(AdmitAnswer::New), admits(&call, 1), 1)
    );
}

#[tokio::test(start_paused = true)]
async fn unexecuted_tries_are_retried_with_the_same_call() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::NotExecuted, AdmitReply::NotExecuted]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(AdmitAnswer::New), admits(&call, 3), 1)
    );
}

#[tokio::test(start_paused = true)]
async fn an_ambiguous_try_that_admitted_the_call_is_answered_by_the_replay() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Ambiguous { executed: true }]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(AdmitAnswer::New), admits(&call, 2), 1),
        "the call is admitted once, by the first try"
    );
}

#[tokio::test(start_paused = true)]
async fn three_unexecuted_tries_prove_the_call_unavailable() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 3]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Err(AdmitFailure::Unavailable), admits(&call, 3), 0)
    );
}

#[tokio::test(start_paused = true)]
async fn three_ambiguous_tries_leave_the_call_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::Ambiguous { executed: false }; 3]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Ambiguous), admits(&call, 3))
    );
}

#[tokio::test(start_paused = true)]
async fn an_ambiguous_try_before_unexecuted_ones_leaves_the_call_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([
        AdmitReply::Ambiguous { executed: false },
        AdmitReply::NotExecuted,
        AdmitReply::NotExecuted,
    ]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Ambiguous), admits(&call, 3)),
        "the last try proves only that it did not run itself"
    );
}

#[tokio::test(start_paused = true)]
async fn an_ambiguous_last_try_leaves_the_call_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([
        AdmitReply::NotExecuted,
        AdmitReply::NotExecuted,
        AdmitReply::Ambiguous { executed: false },
    ]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Ambiguous), admits(&call, 3))
    );
}

#[tokio::test(start_paused = true)]
async fn a_try_without_an_answer_within_the_budget_leaves_the_call_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::NoAnswer]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (Err(AdmitFailure::Ambiguous), admits(&call, 1), WITHIN)
    );
}

#[tokio::test(start_paused = true)]
async fn the_call_deadline_caps_the_budget() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::NoAnswer]);
    let call = new_call();
    let until_deadline = Duration::from_millis(1500);
    let started = Instant::now();

    let admitted = admit_with_retries(&backend, &call, budget(), until_deadline).await;

    assert_eq!(
        (admitted, started.elapsed()),
        (Err(AdmitFailure::Ambiguous), until_deadline)
    );
}

#[tokio::test(start_paused = true)]
async fn retries_stay_within_the_budget() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 3]);
    let call = new_call();
    let started = Instant::now();

    admit_with_retries(&backend, &call, budget(), WITHIN)
        .await
        .unwrap_err();

    assert!(started.elapsed() < WITHIN, "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn no_time_left_before_the_deadline_allows_one_try_only() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 3]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &call, budget(), Duration::ZERO).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Unavailable), admits(&call, 1))
    );
}

#[tokio::test(start_paused = true)]
async fn a_budget_of_one_try_never_retries() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 3]);
    let call = new_call();
    let one_try = AdmitRetryBudget::new(NonZeroU32::MIN, WITHIN);

    let admitted = admit_with_retries(&backend, &call, one_try, WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Unavailable), admits(&call, 1))
    );
}

#[tokio::test(start_paused = true)]
async fn a_conflict_is_not_retried_and_leaves_the_call_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    let call = new_call();
    let earlier = NewCall {
        dispatch_grace: Duration::from_secs(9),
        ..call.clone()
    };
    admit_with_retries(&backend, &earlier, budget(), WITHIN)
        .await
        .unwrap();
    backend.take_calls();

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Ambiguous), admits(&call, 1))
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_the_backend_rejects_as_invalid_is_not_retried_and_leaves_the_call_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    let mut call = new_call();
    call.record.revision = 0;

    let admitted = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Ambiguous), admits(&call, 1))
    );
}

#[tokio::test(start_paused = true)]
async fn an_admission_other_than_this_call_admitted_is_a_contradiction() {
    let backend = FakeBackend::new(backend_clock());
    let throttled = Admission::Throttled {
        quota: "per-tenant".to_owned(),
        retry_after: Duration::from_secs(1),
    };
    let another = Admission::Admitted {
        call_id: CallId::generate(),
        made: Made::New,
    };
    backend.script_admits([
        AdmitReply::Answer(throttled.clone()),
        AdmitReply::Answer(another.clone()),
    ]);
    let call = new_call();

    let first = admit_with_retries(&backend, &call, budget(), WITHIN).await;
    let second = admit_with_retries(&backend, &call, budget(), WITHIN).await;

    assert_eq!(
        (first, second, backend.take_calls()),
        (
            Err(AdmitFailure::Contradicted(throttled)),
            Err(AdmitFailure::Contradicted(another)),
            admits(&call, 2),
        )
    );
}

#[test]
fn the_budget_of_a_command_timeout_is_three_tries_within_three_command_timeouts() {
    assert_eq!(
        AdmitRetryBudget::of_command_timeout(Duration::from_secs(2)),
        Some(AdmitRetryBudget::new(
            NonZeroU32::new(3).unwrap(),
            Duration::from_secs(6)
        ))
    );
}

#[test]
fn a_command_timeout_whose_triple_overflows_has_no_budget() {
    assert_eq!(AdmitRetryBudget::of_command_timeout(Duration::MAX), None);
}

#[test]
fn the_backoff_after_n_failed_tries_is_jittered_up_to_fifty_milliseconds_doubled_n_minus_one_times()
{
    let calls: Vec<CallId> = (0..200).map(|_| CallId::generate()).collect();

    let within_bounds = calls.iter().all(|call_id| {
        (1..=3).all(|failed_tries| {
            backoff(call_id, failed_tries) <= Duration::from_millis(50) * 2u32.pow(failed_tries - 1)
        })
    });
    let distinct: std::collections::BTreeSet<Duration> =
        calls.iter().map(|call_id| backoff(call_id, 1)).collect();

    assert!(within_bounds);
    assert!(
        distinct.len() > 100,
        "jitter spreads calls: {}",
        distinct.len()
    );
}

#[test]
fn the_backoff_of_a_call_is_the_same_every_time() {
    let call_id = CallId::generate();

    assert_eq!(backoff(&call_id, 2), backoff(&call_id, 2));
}
