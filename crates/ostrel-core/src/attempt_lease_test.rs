use std::time::Duration;

use crate::dispatch::retry_timers::RetryTimers;
use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AttemptResult, CallState, ExpiryId, ExpiryKind, ExpirySubject, Next, Resolve, ResolveReason,
    ResolveTarget,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::Ts;

use ostrel_backend::Clock as _;

use super::*;
use crate::attempt_timeout::{TimedOutAttempt, stop_timed_out_attempt};
use crate::call_deadline::reach_deadline;
use crate::span_id_draw::SpanIdDraw;
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::{
    A_QUARTER_SECOND, BroadcastFixture, CallFixture, CallSettings, UNTOUCHED_BRANCH,
    a_quarter_second_after, at_least_once, jittered_fully, retrying,
};
use ostrel_gateway_proto::ostrel::RetryOn;

/// A call whose timeout outlives the lease of the attempt the fixture's responder claimed, so only the lease
/// runs out.
const OUTLIVES_THE_LEASE: CallSettings = CallSettings {
    timeout: Duration::from_secs(120),
    stop_grace: None,
    result_retention: Duration::from_secs(3600),
};

/// Past the 30 s lease the fixture's responder claimed its attempt with.
const PAST_THE_LEASE: Duration = Duration::from_secs(31);

fn lost(attempt: &AttemptRef) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Final,
    }
}

fn responder_lost(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::ResponderLost.into(),
        executed: Executed::Unknown.into(),
        attempts: 1,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

fn deadline_exceeded(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::Unknown.into(),
        attempts: 1,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn a_lost_lease_ends_the_attempt_and_its_call_responder_lost() {
    let fixture = CallFixture::running(OUTLIVES_THE_LEASE).await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id,
            },
            FakeCall::Resolve(lost(&fixture.attempt)),
        ],
        "the transition out of a live attempt removes the entry itself"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(responder_lost(fixture.call_id)),
        "the responder may have run the handler before it went away"
    );
    assert_eq!(fixture.attempt_entry(ExpiryKind::AttemptLease), None);
}

#[tokio::test]
async fn a_lost_lease_completes_a_stopping_attempt_with_the_outcome_its_call_had_pending() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline stops the attempt");
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a stopping attempt still holds its lease");

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(deadline_exceeded(fixture.call_id)),
        "no retry decision is made for an attempt that was already stopping"
    );
}

#[tokio::test]
async fn a_lease_renewed_since_it_was_claimed_is_left_for_the_next_reaper() {
    let fixture = CallFixture::running(OUTLIVES_THE_LEASE).await;
    let (entry, due_at) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lease is not lost");

    assert_eq!(ended, AttemptLeaseEnded::Renewed);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id,
            },
            FakeCall::Resolve(lost(&fixture.attempt)),
            FakeCall::Call {
                call_id: fixture.call_id,
            },
        ],
        "the attempt is still live, so its lease is not acknowledged away"
    );
    assert_eq!(
        fixture.attempt_entry(ExpiryKind::AttemptLease),
        Some((entry, due_at)),
        "a heartbeat moves the entry; acknowledging it would leave the attempt unwatched"
    );
}

#[tokio::test]
async fn the_lease_of_an_attempt_that_already_ended_is_acknowledged() {
    let fixture = CallFixture::running(OUTLIVES_THE_LEASE).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");
    fixture
        .backend
        .complete(
            &fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::new(),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result is recorded");
    let completed = fixture.backend.outcome_of(&fixture.call_id);
    fixture.backend.take_calls();

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lease has nothing left to watch");

    assert_eq!(ended, AttemptLeaseEnded::Gone);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id,
            },
            FakeCall::Resolve(lost(&fixture.attempt)),
            FakeCall::Call {
                call_id: fixture.call_id,
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::AttemptLease,
                ids: vec![entry],
            },
        ]
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        completed,
        "the result the responder reported stands"
    );
}

#[tokio::test]
async fn the_lease_of_an_attempt_of_a_call_nothing_holds_is_acknowledged() {
    let fixture = CallFixture::running(OUTLIVES_THE_LEASE).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");
    let gone = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &gone,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lease has nothing left to watch");

    assert_eq!(ended, AttemptLeaseEnded::Gone);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running),
        "the call the entry was not about is untouched"
    );
}

#[tokio::test]
async fn a_lost_lease_the_backend_did_not_take_is_reported() {
    let fixture = CallFixture::running(OUTLIVES_THE_LEASE).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let failed = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(
        fixture.attempt_entry(ExpiryKind::AttemptLease).is_some(),
        "the attempt keeps its lease for the next reaper"
    );
}

#[tokio::test]
async fn a_lease_whose_call_cannot_be_read_is_reported() {
    let fixture = CallFixture::running(OUTLIVES_THE_LEASE).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");
    fixture.backend.fail(FailingMethod::Call, 1);

    let failed = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
}

#[tokio::test]
async fn a_lease_the_backend_would_not_acknowledge_is_reported() {
    let fixture = CallFixture::running(OUTLIVES_THE_LEASE).await;
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");
    let gone = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    fixture.backend.fail(FailingMethod::AckExpired, 1);

    let failed = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &gone,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
}

/// What the Backend was asked to resolve, in order.
fn resolved(fixture: &CallFixture) -> Vec<Resolve> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Resolve(resolve) = call {
                Some(resolve)
            } else {
                None
            }
        })
        .collect()
}

fn lease_of(fixture: &CallFixture, number: u32) -> ExpiryId {
    fixture
        .backend
        .expiry_entry(
            ExpiryKind::AttemptLease,
            &ExpirySubject::Attempt(fixture.attempt_number(number)),
        )
        .map(|(entry, _due)| entry)
        .expect("a claimed attempt has a lease")
}

fn redeliver(attempt: &AttemptRef, queue_expires_at: Ts) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Redeliver {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queue_expires_at,
        },
    }
}

#[tokio::test]
async fn an_at_least_once_attempt_whose_lease_ends_is_redelivered_at_once_to_its_group() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(2)).await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let entry = lease_of(&fixture, 1);

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(ended, AttemptLeaseEnded::Redelivered);
    assert_eq!(
        resolved(&fixture),
        vec![redeliver(&fixture.attempt, fixture.deadline)],
        "the redelivery waits in the group for as long as the deadline allows"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued)
    );
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), None);
    let record = fixture.record().await;
    assert_eq!(
        (
            record.branches[0].current_attempt,
            record.branches[0].redeliveries,
            record.branches[0].retries,
        ),
        (fixture.attempt_number(2).attempt, 1, 0),
        "a redelivery is the next attempt and costs no retry"
    );
}

#[tokio::test]
async fn a_redelivery_carries_the_id_the_draw_answers_and_an_end_without_one_draws_none() {
    let redelivered = CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(2)).await;
    redelivered
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let entry = lease_of(&redelivered, 1);
    let next = std::sync::atomic::AtomicU64::new(900);
    let draw = SpanIdDraw {
        below: &|_bound| next.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    };

    lease_lost(
        &redelivered.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &redelivered.attempt,
        &BackoffDraw::UNIFORM,
        &draw,
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    let span_id =
        ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::new(901).unwrap());
    assert_eq!(
        resolved(&redelivered),
        vec![Resolve {
            next: Next::Redeliver {
                queue_expires_at: redelivered.deadline,
                span_id,
            },
            ..redeliver(&redelivered.attempt, redelivered.deadline)
        }]
    );
    assert_eq!(next.load(std::sync::atomic::Ordering::SeqCst), 901);

    let at_most_once = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
        policy.max_redeliveries = 3;
    })
    .await;
    at_most_once
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let entry = lease_of(&at_most_once, 1);
    lease_lost(
        &at_most_once.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &at_most_once.attempt,
        &BackoffDraw::UNIFORM,
        &draw,
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");
    assert_eq!(
        next.load(std::sync::atomic::Ordering::SeqCst),
        901,
        "an attempt that ends without a redelivery creates none, so draws no id"
    );
}

#[tokio::test]
async fn an_attempt_is_redelivered_until_max_redeliveries_and_then_ends_responder_lost() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(2)).await;
    let mut ended = Vec::new();
    for number in 1..=3 {
        fixture
            .clock
            .advance(PAST_THE_LEASE)
            .expect("the test clock stays in range");
        let entry = lease_of(&fixture, number);
        ended.push(
            lease_lost(
                &fixture.backend,
                &entry,
                &crate::test_backend::unclaimed(),
                &fixture.attempt_number(number),
                &BackoffDraw::UNIFORM,
                &SpanIdDraw { below: &|_bound| 0 },
                &RetryTimers::disconnected(),
            )
            .await
            .expect("the lost lease is handled"),
        );
        if number < 3 {
            fixture.claim(&format!("claim-{}", number + 1)).await;
        }
    }

    assert_eq!(
        ended,
        [
            AttemptLeaseEnded::Redelivered,
            AttemptLeaseEnded::Redelivered,
            AttemptLeaseEnded::Ended
        ]
    );
    assert_eq!(
        resolved(&fixture).last(),
        Some(&Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(fixture.attempt_number(3)),
            next: Next::Final,
        }),
        "with the redeliveries used up, the attempt falls to the retry rule, which retries nothing here"
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(Outcome {
            attempts: 3,
            ..responder_lost(fixture.call_id)
        }),
        "the redeliveries count in the attempts the outcome reports"
    );
}

#[tokio::test]
async fn an_attempt_of_a_policy_that_allows_no_redelivery_ends_responder_lost() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(0)).await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let entry = lease_of(&fixture, 1);

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(resolved(&fixture), vec![lost(&fixture.attempt)]);
}

#[tokio::test]
async fn an_at_most_once_attempt_is_never_redelivered() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
        policy.max_redeliveries = 3;
    })
    .await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let entry = lease_of(&fixture, 1);

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(resolved(&fixture), vec![lost(&fixture.attempt)]);
}

#[tokio::test]
async fn an_attempt_that_was_stopping_is_not_redelivered() {
    let fixture = CallFixture::running_with(CallSettings::default(), at_least_once(2)).await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline stops the attempt");
    let entry = lease_of(&fixture, 1);
    fixture.backend.take_calls();

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(resolved(&fixture), vec![lost(&fixture.attempt)]);
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(deadline_exceeded(fixture.call_id))
    );
}

#[tokio::test]
async fn an_attempt_is_not_redelivered_once_the_deadline_is_reached() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(2)).await;
    fixture
        .clock
        .advance(Duration::from_secs(121))
        .expect("the test clock stays in range");
    let entry = lease_of(&fixture, 1);

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(resolved(&fixture), vec![lost(&fixture.attempt)]);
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
async fn a_lost_lease_with_no_redelivery_left_is_retried_by_the_rule_of_the_policy() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
        at_least_once(0)(policy);
        retrying(2, &[RetryOn::ResponderLost])(policy);
    })
    .await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let now = fixture.clock.now();
    let retry_at = Ts::try_from(now.unix_micros() + 1_000_000).expect("the test instant is valid");
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Retried);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(fixture.attempt.clone()),
                next: Next::RetryAt(retry_at),
            }))
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff)
    );
    assert_eq!(
        retry_entry(&fixture).map(|(_, due_at)| due_at),
        Some(retry_at)
    );
}

#[tokio::test]
async fn a_lost_lease_is_retried_at_the_time_the_injected_draw_gives() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
        at_least_once(0)(policy);
        retrying(2, &[RetryOn::ResponderLost])(policy);
        jittered_fully(policy);
    })
    .await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let retry_at = a_quarter_second_after(fixture.clock.now());
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &A_QUARTER_SECOND,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Retried);
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(fixture.attempt.clone()),
                next: Next::RetryAt(retry_at),
            }))
    );
}

#[tokio::test]
async fn an_at_most_once_attempt_lost_is_never_retried_even_when_the_policy_lists_the_outcome() {
    let fixture =
        CallFixture::running_with(OUTLIVES_THE_LEASE, retrying(2, &[RetryOn::ResponderLost])).await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::AttemptLease)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(responder_lost(fixture.call_id))
    );
    assert_eq!(retry_entry(&fixture), None);
}

#[tokio::test]
async fn the_lost_lease_of_an_attempt_a_redelivery_replaced_ends_nothing_and_asks_for_no_second_one()
 {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
        at_least_once(3)(policy);
        retrying(3, &[RetryOn::ResponderLost])(policy);
    })
    .await;
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let entry = lease_of(&fixture, 1);
    let first = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is redelivered");
    assert_eq!(first, AttemptLeaseEnded::Redelivered);
    fixture.backend.take_calls();

    let again = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the replayed entry is handled");

    assert_eq!(again, AttemptLeaseEnded::Gone);
    assert_eq!(resolved(&fixture), vec![lost(&fixture.attempt)]);
    let record = fixture.record().await;
    assert_eq!(
        (
            record.branches[0].current_attempt,
            record.branches[0].redeliveries,
            record.branches[0].retries,
        ),
        (fixture.attempt_number(2).attempt, 1, 0),
        "the call stays with the redelivery it already made"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued)
    );
}

/// The attempt timed out and its call waits in backoff for the retry, the handler still running; the lease
/// then runs out.
async fn stopped_for_retry_with_its_lease_lost(
    policy: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot),
) -> (CallFixture, ExpiryId) {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |snapshot| {
        snapshot.attempt_timeout_ms = Some(20_000);
        retrying(3, &[RetryOn::AttemptTimeout, RetryOn::ResponderLost])(snapshot);
        policy(snapshot);
    })
    .await;
    fixture
        .clock
        .advance(Duration::from_secs(21))
        .expect("the test clock stays in range");
    let (timeout, _) = fixture
        .attempt_entry(ExpiryKind::AttemptTimeout)
        .expect("a claimed attempt of a call with an attempt timeout has an entry");
    let stopped = stop_timed_out_attempt(
        &fixture.backend,
        &timeout,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt timed out");
    assert_eq!(stopped, TimedOutAttempt::StoppedForRetry);
    fixture
        .clock
        .advance(Duration::from_secs(10))
        .expect("the test clock stays in range");
    let entry = lease_of(&fixture, 1);
    fixture.backend.take_calls();
    (fixture, entry)
}

async fn assert_ended_alone_with_its_retry_kept(fixture: &CallFixture, entry: &ExpiryId) {
    let retry_at = retry_entry(fixture).map(|(_, due_at)| due_at);
    assert!(retry_at.is_some(), "the retry is scheduled");

    let ended = lease_lost(
        &fixture.backend,
        entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(resolved(fixture), vec![lost(&fixture.attempt)]);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff)
    );
    assert_eq!(retry_entry(fixture).map(|(_, due_at)| due_at), retry_at);
    assert!(
        fixture
            .backend
            .attempt_of(&fixture.call_id)
            .is_some_and(|attempt| attempt.ended_at.is_some()),
        "the stopping attempt ended"
    );
    let record = fixture.record().await;
    assert_eq!(
        (record.branches[0].retries, record.branches[0].redeliveries),
        (1, 0),
        "the lost lease costs neither a second retry nor a redelivery"
    );
}

#[tokio::test]
async fn the_lost_lease_of_a_stopping_attempt_whose_retry_is_scheduled_is_not_a_second_retry() {
    let (fixture, entry) = stopped_for_retry_with_its_lease_lost(at_least_once(0)).await;

    assert_ended_alone_with_its_retry_kept(&fixture, &entry).await;
}

#[tokio::test]
async fn the_lost_lease_of_a_stopping_attempt_whose_retry_is_scheduled_is_not_redelivered() {
    let (fixture, entry) = stopped_for_retry_with_its_lease_lost(at_least_once(2)).await;

    assert_ended_alone_with_its_retry_kept(&fixture, &entry).await;
}

#[tokio::test]
async fn an_attempt_is_redelivered_until_the_instant_before_the_deadline_and_not_at_it() {
    let before = CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(2)).await;
    let at = CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(2)).await;
    for (fixture, micros_left) in [(&before, 1), (&at, 0)] {
        let left = fixture.deadline.unix_micros() - fixture.clock.now().unix_micros() - micros_left;
        fixture
            .clock
            .advance(Duration::from_micros(
                u64::try_from(left).expect("the deadline is ahead"),
            ))
            .expect("the test clock stays in range");
    }

    let early = lease_lost(
        &before.backend,
        &lease_of(&before, 1),
        &crate::test_backend::unclaimed(),
        &before.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");
    let on_time = lease_lost(
        &at.backend,
        &lease_of(&at, 1),
        &crate::test_backend::unclaimed(),
        &at.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(early, AttemptLeaseEnded::Redelivered);
    assert_eq!(on_time, AttemptLeaseEnded::Ended);
    assert_eq!(
        resolved(&before),
        vec![redeliver(&before.attempt, before.deadline)]
    );
    assert_eq!(resolved(&at), vec![lost(&at.attempt)]);
}

async fn assert_stopping_attempt_whose_lease_is_lost_ends_with_the_pending_outcome(
    fixture: &CallFixture,
    pending: Outcome,
) {
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(pending.clone())
    );
    fixture
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let entry = lease_of(fixture, 1);
    fixture.backend.take_calls();

    let ended = lease_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease is handled");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert_eq!(resolved(fixture), vec![lost(&fixture.attempt)]);
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), Some(pending));
}

#[tokio::test]
async fn the_lost_lease_of_an_attempt_stopping_for_a_cancel_is_not_redelivered() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
        at_least_once(2)(policy);
        retrying(3, &[RetryOn::ResponderLost])(policy);
    })
    .await;
    fixture
        .backend
        .cancel(
            ostrel_backend::types::CallSelector::CallId(fixture.call_id),
            ostrel_backend::types::CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .expect("the call is cancelled");

    assert_stopping_attempt_whose_lease_is_lost_ends_with_the_pending_outcome(
        &fixture,
        Outcome {
            code: OutcomeCode::Cancelled.into(),
            executed: Executed::Unknown.into(),
            attempts: 1,
            call_id: fixture.call_id.to_string(),
            ..Outcome::default()
        },
    )
    .await;
}

#[tokio::test]
async fn the_lost_lease_of_an_attempt_stopping_for_its_timeout_is_not_redelivered() {
    let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
        at_least_once(2)(policy);
        policy.attempt_timeout_ms = Some(20_000);
    })
    .await;
    fixture
        .clock
        .advance(Duration::from_secs(21))
        .expect("the test clock stays in range");
    let (timeout, _) = fixture
        .attempt_entry(ExpiryKind::AttemptTimeout)
        .expect("a claimed attempt of a call with an attempt timeout has an entry");
    let stopped = stop_timed_out_attempt(
        &fixture.backend,
        &timeout,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the attempt timed out");
    assert_eq!(stopped, TimedOutAttempt::Stopped);

    assert_stopping_attempt_whose_lease_is_lost_ends_with_the_pending_outcome(
        &fixture,
        Outcome {
            code: OutcomeCode::DeadlineExceeded.into(),
            executed: Executed::Unknown.into(),
            detail_code: "ATTEMPT_TIMEOUT".to_owned(),
            attempts: 1,
            call_id: fixture.call_id.to_string(),
            ..Outcome::default()
        },
    )
    .await;
}

fn retry_entry_of_branch(fleet: &BroadcastFixture, group: &str) -> Option<Ts> {
    fleet
        .backend
        .expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: fleet.call_id,
                branch: Branch::Group(group.parse().expect("the test group name is valid")),
            },
        )
        .map(|(_, due_at)| due_at)
}

#[tokio::test]
async fn a_lost_lease_of_one_branch_redelivers_that_branch_and_touches_no_other() {
    let fleet = BroadcastFixture::running(OUTLIVES_THE_LEASE, at_least_once(1)).await;
    fleet
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let attempt = fleet.attempt("eu", 1);
    let (entry, _) = fleet
        .lease_entry(&attempt)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fleet.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Redelivered);
    assert!(
        fleet
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(attempt.clone()),
                next: Next::Redeliver {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    queue_expires_at: fleet.deadline,
                },
            })),
        "the continuation names the branch"
    );
    assert_eq!(
        fleet.standing("eu").await,
        (CallState::Queued, 2, 0, 1, true),
        "the branch is queued again as its next attempt"
    );
    assert_eq!(fleet.standing("us").await, UNTOUCHED_BRANCH);
}

#[tokio::test]
async fn a_lost_lease_of_one_branch_with_no_redelivery_left_retries_that_branch_alone() {
    let fleet = BroadcastFixture::running(OUTLIVES_THE_LEASE, |policy| {
        at_least_once(0)(policy);
        retrying(2, &[RetryOn::ResponderLost])(policy);
    })
    .await;
    fleet
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let retry_at = Ts::try_from(fleet.clock.now().unix_micros() + 1_000_000)
        .expect("the test instant is valid");
    let attempt = fleet.attempt("us", 1);
    let (entry, _) = fleet
        .lease_entry(&attempt)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fleet.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Retried);
    assert!(
        fleet
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(attempt.clone()),
                next: Next::RetryAt(retry_at),
            })),
        "the continuation names the branch"
    );
    assert_eq!(
        fleet.standing("us").await,
        (CallState::Backoff, 2, 1, 0, false)
    );
    assert_eq!(retry_entry_of_branch(&fleet, "us"), Some(retry_at));
    assert_eq!(retry_entry_of_branch(&fleet, "eu"), None);
    assert_eq!(fleet.standing("eu").await, UNTOUCHED_BRANCH);
}

#[tokio::test]
async fn a_lost_lease_of_one_branch_that_nothing_retries_ends_that_branch_alone() {
    let fleet = BroadcastFixture::running(OUTLIVES_THE_LEASE, |_policy| {}).await;
    fleet
        .clock
        .advance(PAST_THE_LEASE)
        .expect("the test clock stays in range");
    let attempt = fleet.attempt("eu", 1);
    let (entry, _) = fleet
        .lease_entry(&attempt)
        .expect("a claimed attempt has a lease");

    let ended = lease_lost(
        &fleet.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
        &SpanIdDraw { below: &|_bound| 0 },
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the lost lease ends the attempt");

    assert_eq!(ended, AttemptLeaseEnded::Ended);
    assert!(
        fleet
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(attempt.clone()),
                next: Next::Final,
            }))
    );
    let eu = fleet.branch("eu").await;
    assert_eq!(
        (
            eu.state,
            eu.outcome.map(|outcome| (outcome.code, outcome.attempts))
        ),
        (
            CallState::Completed,
            Some((i32::from(OutcomeCode::ResponderLost), 1))
        )
    );
    assert_eq!(fleet.standing("us").await, UNTOUCHED_BRANCH);
    assert_eq!(
        fleet.record().await.state,
        CallState::Running,
        "the Backend decides the Broadcast from its collect rule, not core from one branch's end"
    );
}

mod arming {
    use super::*;
    use crate::dispatch::retry_timers::{ArmedRetry, retry_timers};

    async fn lost_with_a_retry_left() -> (CallFixture, ExpiryId, Ts) {
        let fixture = CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
            at_least_once(0)(policy);
            retrying(2, &[RetryOn::ResponderLost])(policy);
        })
        .await;
        fixture
            .clock
            .advance(PAST_THE_LEASE)
            .expect("the test clock stays in range");
        let retry_at = Ts::try_from(fixture.clock.now().unix_micros() + 1_000_000)
            .expect("the test instant is valid");
        let (entry, _) = fixture
            .attempt_entry(ExpiryKind::AttemptLease)
            .expect("a claimed attempt has a lease");
        (fixture, entry, retry_at)
    }

    #[tokio::test]
    async fn a_lost_lease_the_policy_retries_arms_the_timer_of_its_retry() {
        let (fixture, entry, retry_at) = lost_with_a_retry_left().await;
        let (retries, mut queue) = retry_timers();

        let ended = lease_lost(
            &fixture.backend,
            &entry,
            &crate::test_backend::unclaimed(),
            &fixture.attempt,
            &BackoffDraw::UNIFORM,
            &SpanIdDraw { below: &|_bound| 0 },
            &retries,
        )
        .await
        .expect("the lost lease ends the attempt");

        assert_eq!(ended, AttemptLeaseEnded::Retried);
        let trace =
            crate::test_support::trace_of_the_sample_call(&fixture.backend, fixture.call_id).await;
        assert_eq!(
            queue.armed_so_far(),
            vec![ArmedRetry {
                call_id: fixture.call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::try_from(2)
                    .expect("the retry of the first attempt is the second"),
                at: retry_at,
                trace: Some(trace),
            }]
        );
    }

    #[tokio::test]
    async fn a_lost_lease_the_backend_found_stale_arms_nothing() {
        let (fixture, entry, _) = lost_with_a_retry_left().await;
        fixture.backend.script_resolves([TransitionReply::Stale]);
        let (retries, mut queue) = retry_timers();

        lease_lost(
            &fixture.backend,
            &entry,
            &crate::test_backend::unclaimed(),
            &fixture.attempt,
            &BackoffDraw::UNIFORM,
            &SpanIdDraw { below: &|_bound| 0 },
            &retries,
        )
        .await
        .expect("the lost lease is handled");

        assert_eq!(queue.armed_so_far(), Vec::new());
    }
}
