use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{Admission, DedupRecordState, Made, NewCall};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{Dispatch, Jitter, RetryOn};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::Ts;
use tokio::time::Instant;

use super::*;
use crate::retry_decision::RetryRule;
use crate::test_backend::{AdmitGate, AdmitReply, FakeBackend, FakeCall};
use crate::test_support::{backend_clock, op};

const WITHIN: Duration = Duration::from_secs(6);

/// A clock that moves with the runtime's paused timer, as the node's waits did before they were made on the
/// `Clock` port: it reads the start time plus the time the timer has advanced, and sleeps on the timer.
struct PausedClock {
    origin: Instant,
}

fn paused() -> PausedClock {
    PausedClock {
        origin: Instant::now(),
    }
}

impl Clock for PausedClock {
    fn now(&self) -> Ts {
        let elapsed = i64::try_from(self.origin.elapsed().as_micros()).unwrap();
        Ts::try_from(1_000_000_000_000_000 + elapsed).unwrap()
    }

    fn sleep_until(&self, until: Ts) -> ostrel_backend::Sleep<'_> {
        let remaining = until.unix_micros() - self.now().unix_micros();
        Box::pin(tokio::time::sleep(Duration::from_micros(
            u64::try_from(remaining).unwrap_or(0),
        )))
    }
}

/// The retry rule of an op that lists `retry_on`, tries until the deadline for all practical purposes, waits a
/// hundred milliseconds without jitter and needs a hundred milliseconds to finish a try.
fn following(retry_on: &[RetryOn]) -> AdmissionRetry {
    following_at_most(retry_on, 10_000)
}

fn following_at_most(retry_on: &[RetryOn], max_attempts: u32) -> AdmissionRetry {
    AdmissionRetry::new(
        RetryRule {
            max_attempts,
            initial: Duration::from_millis(100),
            multiplier: 1.0,
            max: Duration::from_millis(100),
            jitter: Jitter::None,
            retry_on: retry_on.to_vec(),
            prefer_different_responder: false,
        },
        Duration::from_secs(1),
        None,
    )
}

fn budget() -> AdmitRetryBudget {
    AdmitRetryBudget::new(NonZeroU32::new(3).unwrap())
}

fn new_call() -> NewCall {
    let call_id = CallId::generate();
    let op = op("acme.orders.v1.Orders/Create");
    NewCall {
        forwarded_token: None,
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
        timeout: Duration::from_secs(3_600),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
    }
}

/// The answer to a call admitted at the time the Backend clock of the test starts at.
fn new_in(call: &NewCall) -> AdmitAnswer {
    AdmitAnswer::New {
        admitted_at: backend_clock().now(),
        deadline: crate::test_support::StartDeadline::deadline(call),
    }
}

fn admits(call: &NewCall, times: usize) -> Vec<FakeCall> {
    vec![FakeCall::Admit(call.clone()); times]
}

#[tokio::test(start_paused = true)]
async fn an_admitted_call_needs_one_try() {
    let backend = FakeBackend::new(backend_clock());
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 1), 1)
    );
}

#[tokio::test(start_paused = true)]
async fn unexecuted_tries_are_retried_with_the_same_call() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::NotExecuted, AdmitReply::NotExecuted]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 3), 1)
    );
}

#[tokio::test(start_paused = true)]
async fn an_ambiguous_try_that_admitted_the_call_is_answered_by_the_replay() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Ambiguous { executed: true }]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 2), 1),
        "the call is admitted once, by the first try"
    );
}

#[tokio::test(start_paused = true)]
async fn three_unexecuted_tries_prove_the_call_unavailable() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 3]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Err(AdmitFailure::Unavailable), admits(&call, 3), 0)
    );
}

#[tokio::test(start_paused = true)]
async fn three_tries_refused_for_the_deletion_of_the_contract_prove_the_call_not_admitted_and_say_why()
 {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::ClosedByDeletion; 3]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Err(AdmitFailure::ContractBeingDeleted), admits(&call, 3), 0)
    );
}

#[tokio::test(start_paused = true)]
async fn three_ambiguous_tries_leave_the_call_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::Ambiguous { executed: false }; 3]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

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

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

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

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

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

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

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

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), until_deadline).await;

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

    admit_with_retries(&backend, &paused(), &call, budget(), WITHIN)
        .await
        .unwrap_err();

    assert!(started.elapsed() < WITHIN, "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn no_time_left_before_the_deadline_allows_one_try_only() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 3]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), Duration::ZERO).await;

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
    let one_try = AdmitRetryBudget::new(NonZeroU32::MIN);

    let admitted = admit_with_retries(&backend, &paused(), &call, one_try, WITHIN).await;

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
    admit_with_retries(&backend, &paused(), &earlier, budget(), WITHIN)
        .await
        .unwrap();
    backend.take_calls();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Ambiguous), admits(&call, 1))
    );
}

#[tokio::test(start_paused = true)]
async fn an_admission_the_backend_rejects_as_invalid_is_not_retried_whatever_the_policy_and_keeps_the_backends_text_for_the_log()
 {
    let backend = FakeBackend::new(backend_clock());
    let mut call = new_call();
    call.record.revision = 0;
    let everything = budget().following(Some(eligible()));

    let admitted = admit_with_retries(&backend, &paused(), &call, everything, WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (
            Err(AdmitFailure::Invalid {
                detail: "the record has revision 0".to_owned()
            }),
            admits(&call, 1)
        )
    );
}

#[tokio::test(start_paused = true)]
async fn an_admission_other_than_this_call_admitted_is_a_contradiction() {
    let backend = FakeBackend::new(backend_clock());
    let attached = Admission::Attached {
        call_id: CallId::generate(),
        record_state: DedupRecordState::InFlight,
        made: Made::New,
    };
    let another = Admission::Admitted {
        call_id: CallId::generate(),
        made: Made::New,
        admitted_at: Ts::UNIX_EPOCH,
        deadline: Ts::UNIX_EPOCH,
    };
    backend.script_admits([
        AdmitReply::Answer(attached.clone()),
        AdmitReply::Answer(another.clone()),
    ]);
    let call = new_call();

    let first = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;
    let second = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (first, second, backend.take_calls()),
        (
            Err(AdmitFailure::Contradicted(attached)),
            Err(AdmitFailure::Contradicted(another)),
            admits(&call, 2),
        )
    );
}

#[test]
fn the_backoff_after_n_tries_is_half_fixed_and_half_jittered_of_a_window_doubling_from_a_hundred_milliseconds()
 {
    let calls: Vec<CallId> = (0..200).map(|_| CallId::generate()).collect();

    let within_bounds = calls.iter().all(|call_id| {
        (1..=3).all(|tries| {
            let window = Duration::from_millis(100) * 2u32.pow(tries - 1);
            (window / 2..=window).contains(&backoff(call_id, tries))
        })
    });
    let distinct: std::collections::BTreeSet<Duration> =
        calls.iter().map(|call_id| backoff(call_id, 1)).collect();

    assert!(within_bounds);
    assert!(
        distinct.len() > 25,
        "jitter spreads calls: {}",
        distinct.len()
    );
}

#[test]
fn the_backoff_of_a_call_is_the_same_every_time() {
    let call_id = CallId::generate();

    assert_eq!(backoff(&call_id, 2), backoff(&call_id, 2));
}

fn eligible() -> AdmissionRetry {
    following(&[RetryOn::Throttled, RetryOn::Unavailable])
}

fn throttled(retry_after: Duration) -> Admission {
    Admission::Throttled {
        quota: "per-tenant".to_owned(),
        retry_after,
    }
}

fn throttled_failure(retry_after: Duration) -> AdmitFailure {
    AdmitFailure::Throttled {
        quota: "per-tenant".to_owned(),
        retry_after,
    }
}

#[tokio::test(start_paused = true)]
async fn a_throttle_is_returned_at_once_to_a_policy_that_does_not_retry_it() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Answer(throttled(Duration::from_secs(2)))]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(throttled_failure(Duration::from_secs(2))),
            admits(&call, 1),
            Duration::ZERO
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttle_is_retried_with_the_same_call_after_its_retry_after() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Answer(throttled(Duration::from_secs(2)))]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 2), 1)
    );
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(2),
        "the wait is the retry_after, not the backoff added to it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttle_whose_retry_after_is_below_the_ops_backoff_waits_the_ops_backoff() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Answer(throttled(Duration::from_millis(1)))]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        WITHIN,
    )
    .await;

    assert_eq!(admitted, Ok(new_in(&call)));
    assert_eq!(
        started.elapsed(),
        Duration::from_millis(100),
        "the wait is the op's backoff, which the rule gives without jitter"
    );
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_that_ends_exactly_at_the_deadline_is_returned_at_once() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Answer(throttled(Duration::from_secs(5)))]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        Duration::from_secs(5),
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(throttled_failure(Duration::from_secs(5))),
            admits(&call, 1),
            Duration::ZERO
        )
    );
}

fn after(delay: Duration, then: AdmitReply) -> AdmitReply {
    AdmitReply::After {
        delay,
        then: Box::new(then),
    }
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_that_leaves_exactly_the_time_a_try_needs_is_waited_out_and_the_try_is_answered()
 {
    let backend = FakeBackend::new(backend_clock());
    let retry_after = Duration::from_secs(5).saturating_sub(ADMIT_TRY_FLOOR);
    backend.script_admits([
        AdmitReply::Answer(throttled(retry_after)),
        after(ADMIT_TRY_FLOOR, AdmitReply::Apply),
    ]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        Duration::from_secs(5),
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (Ok(new_in(&call)), admits(&call, 2), Duration::from_secs(5))
    );
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_that_leaves_less_than_the_time_a_try_needs_ends_the_call_throttled_without_a_try()
 {
    let backend = FakeBackend::new(backend_clock());
    let retry_after =
        Duration::from_secs(5).saturating_sub(ADMIT_TRY_FLOOR) + Duration::from_micros(1);
    backend.script_admits([
        AdmitReply::Answer(throttled(retry_after)),
        after(ADMIT_TRY_FLOOR, AdmitReply::Apply),
    ]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        Duration::from_secs(5),
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(throttled_failure(retry_after)),
            admits(&call, 1),
            Duration::ZERO
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_backoff_that_leaves_less_than_the_time_a_try_needs_ends_an_unavailable_call_without_a_try()
 {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::NotExecuted, AdmitReply::NotExecuted]);
    let call = new_call();
    let started = Instant::now();
    let until_deadline =
        (backoff(&call.call_id, 1) + ADMIT_TRY_FLOOR).saturating_sub(Duration::from_micros(1));

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following(&[RetryOn::Unavailable]))),
        until_deadline,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(AdmitFailure::Unavailable),
            admits(&call, 1),
            Duration::ZERO
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_try_sent_after_throttles_that_does_not_answer_in_the_time_left_is_ambiguous() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([
        AdmitReply::Answer(throttled(Duration::from_secs(1))),
        after(Duration::from_secs(60), AdmitReply::Apply),
    ]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        Duration::from_secs(5),
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(AdmitFailure::Ambiguous),
            admits(&call, 2),
            Duration::from_secs(5)
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttle_after_an_ambiguous_try_is_the_answer_of_a_policy_that_does_not_retry_it() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([
        AdmitReply::Ambiguous { executed: false },
        AdmitReply::Answer(throttled(Duration::from_secs(1))),
    ]);
    let call = new_call();

    let admitted = admit_with_retries(&backend, &paused(), &call, budget(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (
            Err(throttled_failure(Duration::from_secs(1))),
            admits(&call, 2)
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttle_after_an_ambiguous_try_is_retried_by_a_policy_that_retries_it() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([
        AdmitReply::Ambiguous { executed: false },
        AdmitReply::Answer(throttled(Duration::from_secs(1))),
    ]);
    let call = new_call();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following(&[RetryOn::Throttled]))),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 3), 1)
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttle_is_not_a_failed_try_of_the_three_a_policy_that_does_not_retry_unavailable_has()
{
    let throttled_only = budget().following(Some(following(&[RetryOn::Throttled])));
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([
        AdmitReply::Answer(throttled(Duration::ZERO)),
        AdmitReply::NotExecuted,
        AdmitReply::NotExecuted,
    ]);
    let call = new_call();

    let admitted =
        admit_with_retries(&backend, &paused(), &call, throttled_only.clone(), WITHIN).await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 4), 1)
    );

    let unavailable = FakeBackend::new(backend_clock());
    unavailable.script_admits([
        AdmitReply::Answer(throttled(Duration::ZERO)),
        AdmitReply::NotExecuted,
        AdmitReply::NotExecuted,
        AdmitReply::NotExecuted,
    ]);
    let other = new_call();

    let ended = admit_with_retries(&unavailable, &paused(), &other, throttled_only, WITHIN).await;

    assert_eq!(
        (ended, unavailable.take_calls().len()),
        (Err(AdmitFailure::Unavailable), 4),
        "three failed tries end it, the throttle before them not counted"
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttle_without_a_retry_after_still_waits_the_backoff_floor_between_tries() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::Answer(throttled(Duration::ZERO)); 5]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls().len()),
        (Ok(new_in(&call)), 6)
    );
    assert!(
        started.elapsed() >= BACKOFF_FLOOR * 5,
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttle_that_lasts_to_the_deadline_ends_the_call_with_its_last_retry_after() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![
        AdmitReply::Answer(throttled(Duration::from_secs(1)));
        100
    ]);
    let call = new_call();
    let until_deadline = Duration::from_millis(3500);
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        until_deadline,
    )
    .await;

    assert_eq!(admitted, Err(throttled_failure(Duration::from_secs(1))));
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(3),
        "three waits of the retry_after, and no fourth one: it would end at 4 s"
    );
    assert_eq!(backend.take_calls().len(), 4);
    assert_eq!(backend.admitted().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_that_ends_past_the_deadline_is_returned_at_once() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Answer(throttled(Duration::from_secs(10)))]);
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        Duration::from_secs(5),
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(throttled_failure(Duration::from_secs(10))),
            admits(&call, 1),
            Duration::ZERO
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_policy_that_retries_only_unavailable_returns_a_throttle_at_once() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::Answer(throttled(Duration::from_secs(1)))]);
    let call = new_call();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following(&[RetryOn::Unavailable]))),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (
            Err(throttled_failure(Duration::from_secs(1))),
            admits(&call, 1)
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_policy_that_retries_unavailable_tries_until_the_deadline_and_not_three_times() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 5]);
    let call = new_call();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 6), 1)
    );
}

#[tokio::test(start_paused = true)]
async fn a_backend_that_stays_unavailable_ends_the_call_unavailable_at_the_deadline_at_the_latest()
{
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 1000]);
    let call = new_call();
    let until_deadline = Duration::from_secs(4);
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        until_deadline,
    )
    .await;

    assert_eq!(admitted, Err(AdmitFailure::Unavailable));
    assert!(
        started.elapsed() <= until_deadline,
        "{:?}",
        started.elapsed()
    );
    assert!(backend.take_calls().len() > 3);
}

#[tokio::test(start_paused = true)]
async fn an_ambiguous_admission_is_replayed_until_the_backend_answers_and_makes_one_call() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([
        AdmitReply::Ambiguous { executed: true },
        AdmitReply::Ambiguous { executed: false },
        AdmitReply::NotExecuted,
        AdmitReply::NotExecuted,
    ]);
    let call = new_call();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        WITHIN,
    )
    .await;

    assert_eq!(
        (
            admitted,
            backend.take_calls().len(),
            backend.admitted().len()
        ),
        (Ok(new_in(&call)), 5, 1)
    );
}

#[tokio::test(start_paused = true)]
async fn an_admission_never_proved_unexecuted_ends_ambiguous_at_the_deadline() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::Ambiguous { executed: false }; 1000]);
    let call = new_call();
    let until_deadline = Duration::from_secs(4);
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        until_deadline,
    )
    .await;

    assert_eq!(admitted, Err(AdmitFailure::Ambiguous));
    assert!(
        started.elapsed() <= until_deadline,
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_conflict_for_a_call_that_claims_no_key_is_a_contradiction_and_is_never_retried_whatever_the_policy()
 {
    let backend = FakeBackend::new(backend_clock());
    let held = CallId::generate();
    backend.script_admits([AdmitReply::Answer(Admission::Conflict {
        call_id: held,
        made: Made::New,
    })]);
    let call = new_call();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(eligible())),
        WITHIN,
    )
    .await;

    assert_eq!(
        admitted,
        Err(AdmitFailure::Contradicted(Admission::Conflict {
            call_id: held,
            made: Made::New,
        }))
    );
    assert_eq!(backend.take_calls(), admits(&call, 1));
}

#[test]
fn the_backoff_never_falls_below_the_floor_nor_passes_the_cap() {
    let calls: Vec<CallId> = (0..200).map(|_| CallId::generate()).collect();

    let within_bounds = calls.iter().all(|call_id| {
        [1, 2, 3, 5, 8, 20, 64, u32::MAX]
            .iter()
            .all(|failed_tries| {
                let delay = backoff(call_id, *failed_tries);
                BACKOFF_FLOOR <= delay && delay <= BACKOFF_CAP
            })
    });

    assert!(within_bounds);
}

#[test]
fn the_backoff_grows_from_the_floor_to_the_cap() {
    let calls: Vec<CallId> = (0..200).map(|_| CallId::generate()).collect();
    let longest = |failed_tries| {
        calls
            .iter()
            .map(|call_id| backoff(call_id, failed_tries))
            .max()
            .unwrap()
    };

    assert!(longest(1) < longest(4));
    assert!(longest(10) > BACKOFF_CAP * 9 / 10);
}

fn throttled_every_time(times: usize) -> Vec<AdmitReply> {
    vec![AdmitReply::Answer(throttled(Duration::ZERO)); times]
}

#[tokio::test(start_paused = true)]
async fn a_policy_that_allows_one_attempt_tries_a_throttled_admission_once() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(throttled_every_time(5));
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following_at_most(&[RetryOn::Throttled], 1))),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(throttled_failure(Duration::ZERO)),
            admits(&call, 1),
            Duration::ZERO
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_policy_that_allows_two_attempts_tries_a_throttled_admission_twice() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(throttled_every_time(5));
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following_at_most(&[RetryOn::Throttled], 2))),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(throttled_failure(Duration::ZERO)),
            admits(&call, 2),
            Duration::from_millis(100)
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_policy_that_allows_three_attempts_tries_a_throttled_admission_three_times() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(throttled_every_time(5));
    let call = new_call();
    let started = Instant::now();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following_at_most(&[RetryOn::Throttled], 3))),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), started.elapsed()),
        (
            Err(throttled_failure(Duration::ZERO)),
            admits(&call, 3),
            Duration::from_millis(200)
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_throttled_admission_is_admitted_by_the_last_try_the_attempts_allow() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(throttled_every_time(2));
    let call = new_call();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following_at_most(&[RetryOn::Throttled], 3))),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls(), backend.admitted().len()),
        (Ok(new_in(&call)), admits(&call, 3), 1)
    );
}

#[tokio::test(start_paused = true)]
async fn a_policy_that_retries_unavailable_with_five_attempts_tries_an_unavailable_backend_five_times()
 {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits(vec![AdmitReply::NotExecuted; 8]);
    let call = new_call();

    let admitted = admit_with_retries(
        &backend,
        &paused(),
        &call,
        budget().following(Some(following_at_most(&[RetryOn::Unavailable], 5))),
        WITHIN,
    )
    .await;

    assert_eq!(
        (admitted, backend.take_calls()),
        (Err(AdmitFailure::Unavailable), admits(&call, 5))
    );
}

mod on_the_injected_clock {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Waker};

    use ostrel_backend::ManualClock;

    use super::*;

    type Admitting<'a> = Pin<Box<dyn Future<Output = Result<AdmitAnswer, AdmitFailure>> + 'a>>;

    fn manual() -> Arc<ManualClock> {
        Arc::new(ManualClock::new(
            Ts::try_from(1_000_000_000_000_000).unwrap(),
        ))
    }

    fn poll_once(admitting: &mut Admitting<'_>) -> Poll<Result<AdmitAnswer, AdmitFailure>> {
        admitting
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }

    fn start<'a>(
        backend: &'a FakeBackend,
        clock: &'a ManualClock,
        call: &'a NewCall,
        budget: AdmitRetryBudget,
        until_deadline: Duration,
    ) -> Admitting<'a> {
        Box::pin(admit_with_retries(
            backend,
            clock,
            call,
            budget,
            until_deadline,
        ))
    }

    #[tokio::test]
    async fn a_throttled_admission_asks_again_when_the_clock_has_moved_by_its_retry_after() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::Answer(throttled(Duration::from_secs(2)))]);
        let call = new_call();
        let clock = manual();
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            WITHIN,
        );

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(
            (backend.take_calls(), clock.sleepers()),
            (admits(&call, 1), 1)
        );
        clock.advance(Duration::from_micros(1_999_999)).unwrap();
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(backend.take_calls(), admits(&call, 0));
        clock.advance(Duration::from_micros(1)).unwrap();

        assert_eq!(poll_once(&mut admitting), Poll::Ready(Ok(new_in(&call))));
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    #[tokio::test]
    async fn an_unavailable_backend_is_asked_again_when_the_clock_has_moved_by_the_nodes_backoff() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::NotExecuted]);
        let call = new_call();
        let clock = manual();
        let wait = backoff(&call.call_id, 1);
        let mut admitting = start(&backend, &clock, &call, budget(), WITHIN);

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(
            (backend.take_calls(), clock.sleepers()),
            (admits(&call, 1), 1)
        );
        clock
            .advance(wait.checked_sub(Duration::from_micros(1)).unwrap())
            .unwrap();
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(backend.take_calls(), admits(&call, 0));
        clock.advance(Duration::from_micros(1)).unwrap();

        assert_eq!(poll_once(&mut admitting), Poll::Ready(Ok(new_in(&call))));
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    #[tokio::test]
    async fn the_time_a_deadline_has_left_is_counted_on_the_injected_clock() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([
            AdmitReply::Answer(throttled(Duration::from_secs(1))),
            AdmitReply::Answer(throttled(Duration::from_millis(2_500))),
        ]);
        let call = new_call();
        let clock = manual();
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            Duration::from_secs(3),
        );

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        clock.advance(Duration::from_secs(1)).unwrap();

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(throttled_failure(Duration::from_millis(2_500))))
        );
        assert_eq!(backend.take_calls(), admits(&call, 2));
    }

    #[tokio::test]
    async fn a_throttled_admission_never_asks_again_while_the_clock_stands_still() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::Answer(throttled(Duration::from_millis(100)))]);
        let call = new_call();
        let clock = manual();
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            WITHIN,
        );

        let polls = (0..3)
            .map(|_| poll_once(&mut admitting))
            .collect::<Vec<_>>();

        assert_eq!(polls, vec![Poll::Pending; 3]);
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    #[tokio::test]
    async fn a_throttle_answered_after_the_clock_passed_its_retry_after_is_still_waited_out_from_its_answer()
     {
        let backend = FakeBackend::new(backend_clock());
        let gate = Arc::new(AdmitGate::default());
        backend.script_admits([AdmitReply::Held {
            gate: Arc::clone(&gate),
            then: Box::new(AdmitReply::Answer(throttled(Duration::from_secs(2)))),
        }]);
        let call = new_call();
        let clock = manual();
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            WITHIN,
        );
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        gate.entered().await;

        clock.advance(Duration::from_secs(3)).unwrap();
        gate.release();

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(backend.take_calls(), admits(&call, 1));
        clock.advance(Duration::from_secs(2)).unwrap();

        assert_eq!(poll_once(&mut admitting), Poll::Ready(Ok(new_in(&call))));
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    #[tokio::test]
    async fn a_throttle_is_retried_a_retry_after_after_it_was_answered_not_after_it_was_asked() {
        let backend = FakeBackend::new(backend_clock());
        let gate = Arc::new(AdmitGate::default());
        backend.script_admits([AdmitReply::Held {
            gate: Arc::clone(&gate),
            then: Box::new(AdmitReply::Answer(throttled(Duration::from_secs(2)))),
        }]);
        let call = new_call();
        let clock = manual();
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            WITHIN,
        );
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        gate.entered().await;
        clock.advance(Duration::from_secs(1)).unwrap();
        gate.release();

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        clock.advance(Duration::from_micros(1_999_999)).unwrap();
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(backend.take_calls(), admits(&call, 1));
        clock.advance(Duration::from_micros(1)).unwrap();

        assert_eq!(poll_once(&mut admitting), Poll::Ready(Ok(new_in(&call))));
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    #[tokio::test]
    async fn an_unavailable_backend_is_asked_again_a_backoff_after_it_answered_not_after_it_was_asked()
     {
        let backend = FakeBackend::new(backend_clock());
        let gate = Arc::new(AdmitGate::default());
        backend.script_admits([AdmitReply::Held {
            gate: Arc::clone(&gate),
            then: Box::new(AdmitReply::NotExecuted),
        }]);
        let call = new_call();
        let clock = manual();
        let wait = backoff(&call.call_id, 1);
        let mut admitting = start(&backend, &clock, &call, budget(), WITHIN);
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        gate.entered().await;
        clock.advance(Duration::from_secs(1)).unwrap();
        gate.release();

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        clock
            .advance(wait.checked_sub(Duration::from_micros(1)).unwrap())
            .unwrap();
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(backend.take_calls(), admits(&call, 1));
        clock.advance(Duration::from_micros(1)).unwrap();

        assert_eq!(poll_once(&mut admitting), Poll::Ready(Ok(new_in(&call))));
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    #[tokio::test]
    async fn the_time_a_try_took_to_be_answered_counts_against_the_deadline_of_the_retry_it_decides()
     {
        let backend = FakeBackend::new(backend_clock());
        let gate = Arc::new(AdmitGate::default());
        backend.script_admits([AdmitReply::Held {
            gate: Arc::clone(&gate),
            then: Box::new(AdmitReply::Answer(throttled(Duration::from_millis(2_500)))),
        }]);
        let call = new_call();
        let clock = manual();
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            Duration::from_secs(3),
        );
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        gate.entered().await;
        clock.advance(Duration::from_secs(1)).unwrap();
        gate.release();

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(throttled_failure(Duration::from_millis(2_500))))
        );
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    const THE_WAIT: Duration = Duration::from_millis(100);

    fn manual_ending_in(micros_left: i64) -> Arc<ManualClock> {
        Arc::new(ManualClock::new(
            Ts::try_from(i64::MAX - micros_left).unwrap(),
        ))
    }

    #[tokio::test]
    async fn a_wait_that_ends_exactly_at_the_largest_time_is_slept() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::Answer(throttled(THE_WAIT))]);
        let call = new_call();
        let clock = manual_ending_in(100_000);
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            WITHIN,
        );

        assert_eq!(poll_once(&mut admitting), Poll::Pending);

        assert_eq!(
            (backend.take_calls(), clock.sleepers()),
            (admits(&call, 1), 1)
        );
    }

    #[tokio::test]
    async fn a_throttle_whose_wait_would_end_past_the_largest_time_ends_the_call_throttled_without_another_try()
     {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::Answer(throttled(THE_WAIT))]);
        let call = new_call();
        let clock = manual_ending_in(99_999);
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            WITHIN,
        );

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(throttled_failure(THE_WAIT)))
        );

        assert_eq!(
            (backend.take_calls(), clock.sleepers()),
            (admits(&call, 1), 0)
        );
    }

    #[tokio::test]
    async fn an_unavailable_backend_whose_wait_would_end_past_the_largest_time_ends_the_call_unavailable()
     {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::NotExecuted]);
        let call = new_call();
        let clock = manual_ending_in(49_999);
        let mut admitting = start(&backend, &clock, &call, budget(), WITHIN);

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(AdmitFailure::Unavailable))
        );

        assert_eq!(
            (backend.take_calls(), clock.sleepers()),
            (admits(&call, 1), 0)
        );
    }

    #[tokio::test]
    async fn an_unavailable_backend_the_rule_retries_whose_wait_would_end_past_the_largest_time_ends_the_call_unavailable()
     {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::NotExecuted]);
        let call = new_call();
        let clock = manual_ending_in(49_999);
        let mut admitting = start(
            &backend,
            &clock,
            &call,
            budget().following(Some(eligible())),
            WITHIN,
        );

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(AdmitFailure::Unavailable))
        );

        assert_eq!(
            (backend.take_calls(), clock.sleepers()),
            (admits(&call, 1), 0)
        );
    }

    #[tokio::test]
    async fn an_ambiguous_try_whose_wait_would_end_past_the_largest_time_ends_the_call_ambiguous() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::Ambiguous { executed: true }]);
        let call = new_call();
        let clock = manual_ending_in(49_999);
        let mut admitting = start(&backend, &clock, &call, budget(), WITHIN);

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(AdmitFailure::Ambiguous))
        );

        assert_eq!(
            (backend.take_calls(), clock.sleepers()),
            (admits(&call, 1), 0)
        );
    }

    #[tokio::test]
    async fn a_try_without_an_answer_ends_ambiguous_when_the_clock_reaches_the_deadline() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::NoAnswer]);
        let call = new_call();
        let clock = manual();
        let mut admitting = start(&backend, &clock, &call, budget(), WITHIN);

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(clock.sleepers(), 1);
        clock
            .advance(WITHIN.checked_sub(Duration::from_micros(1)).unwrap())
            .unwrap();
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        clock.advance(Duration::from_micros(1)).unwrap();

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(AdmitFailure::Ambiguous))
        );
        assert_eq!(backend.take_calls(), admits(&call, 1));
    }

    #[tokio::test]
    async fn the_bound_of_a_later_try_counts_from_the_start_of_the_admission() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::NotExecuted, AdmitReply::NoAnswer]);
        let call = new_call();
        let clock = manual();
        let wait = backoff(&call.call_id, 1);
        let mut admitting = start(&backend, &clock, &call, budget(), WITHIN);
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        clock.advance(wait).unwrap();
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(backend.take_calls(), admits(&call, 2));

        clock
            .advance(
                WITHIN
                    .checked_sub(wait)
                    .and_then(|left| left.checked_sub(Duration::from_micros(1)))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        clock.advance(Duration::from_micros(1)).unwrap();

        assert_eq!(
            poll_once(&mut admitting),
            Poll::Ready(Err(AdmitFailure::Ambiguous))
        );
    }

    #[tokio::test]
    async fn a_try_is_not_bound_by_a_deadline_past_the_largest_time() {
        let backend = FakeBackend::new(backend_clock());
        backend.script_admits([AdmitReply::NoAnswer]);
        let call = new_call();
        let clock = manual_ending_in(1_000);
        let mut admitting = start(&backend, &clock, &call, budget(), WITHIN);

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        clock.advance(Duration::from_micros(1_000)).unwrap();

        assert_eq!(poll_once(&mut admitting), Poll::Pending);
        assert_eq!(clock.sleepers(), 0);
    }
}
