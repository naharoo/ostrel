//! What a move says the end of an attempt led to, so that an observer counts a retry or a redelivery from the
//! answer alone: a Broadcast branch's call state stays `RUNNING` through both, so the state cannot tell them.
//! Every scenario compares the first answer with the answer to the same request sent again, which names what
//! the first one named.

use std::time::Duration;

use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode};

use super::move_identity::{
    ATTEMPT_TIMEOUT, BILLING, Passing, RETRY_AFTER, accepted, admitted, applied, branch_attempt,
    broadcast_running, running, running_reporting_every,
};
use super::retrying::{lost, number, of_attempt, queue_expired, timed_out};
use super::samples::{
    ATTEMPT_LEASE_TTL, attempt_span_id, dispatch_to, group, later, redelivery_until,
    unicast_attempt,
};
use super::scenarios::{app_error, ok_result};
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::Backend;
use crate::types::{CallState, CollectRule, LedTo, Moved, Next, ResolveReason};

const QUEUE_FOR: Duration = Duration::from_secs(5);
const PROGRESS_INTERVAL: Duration = Duration::from_secs(5);

fn assert_led_to(what: &str, moved: &Moved, expected: &LedTo) {
    assert_eq!(&moved.call.led_to, expected, "{what}");
}

/// The code of the outcome of the attempt a move says is retried, if it says one is.
fn retried_after(moved: &Moved) -> Option<OutcomeCode> {
    match &moved.call.led_to {
        LedTo::Retry { outcome, .. } => Some(outcome.code()),
        LedTo::Nothing | LedTo::Redelivery { .. } => None,
    }
}

/// The outcome the one attempt a move lists ended with.
fn outcome_of_the_attempt(what: &'static str, moved: &Moved) -> Result<Outcome, ConformanceError> {
    match moved.attempts.as_slice() {
        [attempt] => attempt
            .outcome
            .clone()
            .ok_or(ConformanceError::Setup { what }),
        _ => Err(ConformanceError::Setup { what }),
    }
}

fn redelivery_in(name: &str) -> LedTo {
    LedTo::Redelivery { group: group(name) }
}

pub async fn f250_a_move_says_whether_the_end_of_an_attempt_led_to_a_retry_or_a_redelivery<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_result_says_what_it_led_to_and_its_replay_says_the_same(factory).await?;
    an_attempt_lost_says_what_it_led_to(factory).await?;
    a_queue_expiry_no_responder_claimed_says_what_it_led_to(factory).await?;
    an_attempt_stopped_for_a_retry_says_it_and_its_late_result_says_nothing(factory).await?;
    an_attempt_that_missed_its_progress_report_and_is_stopped_for_a_retry_says_responder_failed(
        factory,
    )
    .await
}

async fn a_result_says_what_it_led_to_and_its_replay_says_the_same<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
    let mut time = Passing::new();
    time.on(&fixture).await?;
    let ended = accepted(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    assert_led_to("a final result", &ended, &LedTo::Nothing);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
    let mut time = Passing::new();
    time.on(&fixture).await?;
    let retry_at = later(backend.now().await?, RETRY_AFTER);
    let first = accepted(
        backend
            .complete(&attempt, app_error(true), Next::RetryAt(retry_at))
            .await?,
    )?;
    assert_eq!(
        (first.call.left, first.call.entered),
        (CallState::Running, CallState::Backoff)
    );
    let retried = outcome_of_the_attempt("the retried attempt has its outcome", &first)?;
    assert_led_to(
        "a retryable error",
        &first,
        &LedTo::Retry {
            outcome: retried.clone(),
            attempt: number(2),
            at: retry_at,
        },
    );
    time.on(&fixture).await?;
    let again = accepted(
        backend
            .complete(&attempt, app_error(true), Next::RetryAt(retry_at))
            .await?,
    )?;
    assert_led_to(
        "the same error sent again",
        &again,
        &LedTo::Retry {
            outcome: retried,
            attempt: number(2),
            at: retry_at,
        },
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
    let mut time = Passing::new();
    time.on(&fixture).await?;
    let queue_expires_at = later(backend.now().await?, QUEUE_FOR);
    let first = accepted(
        backend
            .complete(
                &attempt,
                app_error(true),
                redelivery_until(queue_expires_at),
            )
            .await?,
    )?;
    assert_eq!(
        (first.call.left, first.call.entered),
        (CallState::Running, CallState::Queued)
    );
    assert_led_to("a redelivered result", &first, &redelivery_in(BILLING));
    time.on(&fixture).await?;
    let again = accepted(
        backend
            .complete(
                &attempt,
                app_error(true),
                redelivery_until(queue_expires_at),
            )
            .await?,
    )?;
    assert_led_to(
        "the same result sent again",
        &again,
        &redelivery_in(BILLING),
    );
    Ok(())
}

async fn an_attempt_lost_says_what_it_led_to<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (what, next_of) in [
        ("a loss with a retry", Some(false)),
        ("a loss with a redelivery", Some(true)),
        ("a loss that is final", None),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let (_call, _whose, attempt) = running(&fixture, ExchangePattern::Channel).await?;
        let lease_ends = later(backend.now().await?, ATTEMPT_LEASE_TTL);
        fixture.clock().set(lease_ends)?;
        let retry_at = later(lease_ends, RETRY_AFTER);
        let next = match next_of {
            Some(false) => Next::RetryAt(retry_at),
            Some(true) => Next::Redeliver {
                span_id: attempt_span_id(),
                queue_expires_at: later(lease_ends, QUEUE_FOR),
            },
            None => Next::Final,
        };
        let moved = applied(backend.resolve(lost(&attempt, next)).await?)?;
        let expected = match next_of {
            Some(false) => {
                let retried = outcome_of_the_attempt(what, &moved)?;
                assert_eq!(retried.code(), OutcomeCode::ResponderLost, "{what}");
                LedTo::Retry {
                    outcome: retried,
                    attempt: number(2),
                    at: retry_at,
                }
            }
            Some(true) => redelivery_in(BILLING),
            None => LedTo::Nothing,
        };
        assert_led_to(what, &moved, &expected);
    }
    Ok(())
}

async fn a_queue_expiry_no_responder_claimed_says_what_it_led_to<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for retries in [true, false] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
        let queue_expires_at = later(whose.admitted_at, QUEUE_FOR);
        backend
            .dispatch(
                &call.call_id,
                dispatch_to(&group(BILLING), queue_expires_at),
            )
            .await?;
        fixture.clock().set(queue_expires_at)?;
        let next = if retries {
            Next::RetryAt(later(queue_expires_at, RETRY_AFTER))
        } else {
            Next::Final
        };
        let moved = applied(
            backend
                .resolve(queue_expired(
                    &unicast_attempt(call.call_id, 1),
                    OutcomeCode::NoResponders,
                    next,
                ))
                .await?,
        )?;
        if retries {
            assert_eq!(
                retried_after(&moved),
                Some(OutcomeCode::NoResponders),
                "a queue expiry with a retry"
            );
        } else {
            assert_led_to("a queue expiry", &moved, &LedTo::Nothing);
        }
    }
    Ok(())
}

async fn an_attempt_stopped_for_a_retry_says_it_and_its_late_result_says_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
    let timeout_at = later(backend.now().await?, ATTEMPT_TIMEOUT);
    fixture.clock().set(timeout_at)?;
    let stopped = applied(
        backend
            .resolve(timed_out(
                &attempt,
                Next::StopAndRetryAt(later(timeout_at, RETRY_AFTER)),
            ))
            .await?,
    )?;
    assert_eq!(
        retried_after(&stopped),
        Some(OutcomeCode::DeadlineExceeded),
        "an attempt timed out and stopped for a retry"
    );

    let mut time = Passing::new();
    time.on(&fixture).await?;
    let late = accepted(
        backend
            .complete(&attempt, ok_result("late"), Next::Final)
            .await?,
    )?;
    assert_led_to(
        "the late result of the stopped attempt",
        &late,
        &LedTo::Nothing,
    );
    time.on(&fixture).await?;
    let late_again = accepted(
        backend
            .complete(&attempt, ok_result("late"), Next::Final)
            .await?,
    )?;
    assert_led_to("the late result sent again", &late_again, &LedTo::Nothing);
    Ok(())
}

pub async fn f251_a_move_of_a_broadcast_branch_says_what_the_end_of_its_attempt_led_to<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_branch_that_retries_says_so_and_its_sibling_that_ends_says_nothing(factory).await?;
    a_branch_that_is_redelivered_says_so_in_its_own_group(factory).await?;
    a_branch_whose_attempt_is_lost_says_what_it_led_to_in_its_own_group(factory).await
}

async fn a_branch_that_retries_says_so_and_its_sibling_that_ends_says_nothing<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
    let eu = branch_attempt(call.call_id, "eu");
    let us = branch_attempt(call.call_id, "us");

    time.on(&fixture).await?;
    let retry_at = later(backend.now().await?, RETRY_AFTER);
    let retried = accepted(
        backend
            .complete(&eu, app_error(true), Next::RetryAt(retry_at))
            .await?,
    )?;
    assert_eq!(
        (retried.call.left, retried.call.entered),
        (CallState::Running, CallState::Running),
        "the call keeps running through the retry of one branch"
    );
    let outcome = outcome_of_the_attempt("the retried branch has its outcome", &retried)?;
    assert_led_to(
        "a retryable error of the eu branch",
        &retried,
        &LedTo::Retry {
            outcome: outcome.clone(),
            attempt: number(2),
            at: retry_at,
        },
    );
    time.on(&fixture).await?;
    let retried_again = accepted(
        backend
            .complete(&eu, app_error(true), Next::RetryAt(retry_at))
            .await?,
    )?;
    assert_led_to(
        "the same error sent again",
        &retried_again,
        &LedTo::Retry {
            outcome,
            attempt: number(2),
            at: retry_at,
        },
    );

    time.on(&fixture).await?;
    let ended = accepted(backend.complete(&us, ok_result("us"), Next::Final).await?)?;
    assert_led_to("a final result of the us branch", &ended, &LedTo::Nothing);
    Ok(())
}

async fn a_branch_that_is_redelivered_says_so_in_its_own_group<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
    let us = branch_attempt(call.call_id, "us");

    time.on(&fixture).await?;
    let queue_expires_at = later(backend.now().await?, QUEUE_FOR);
    let redelivered = accepted(
        backend
            .complete(&us, app_error(true), redelivery_until(queue_expires_at))
            .await?,
    )?;
    assert_eq!(
        (redelivered.call.left, redelivered.call.entered),
        (CallState::Running, CallState::Running),
        "the call keeps running through the redelivery of one branch"
    );
    assert_led_to(
        "a redelivered result of the us branch",
        &redelivered,
        &redelivery_in("us"),
    );
    time.on(&fixture).await?;
    let redelivered_again = accepted(
        backend
            .complete(&us, app_error(true), redelivery_until(queue_expires_at))
            .await?,
    )?;
    assert_led_to(
        "the same result sent again",
        &redelivered_again,
        &redelivery_in("us"),
    );
    Ok(())
}

async fn an_attempt_that_missed_its_progress_report_and_is_stopped_for_a_retry_says_responder_failed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, _whose, attempt) = running_reporting_every(
        &fixture,
        ExchangePattern::RequestResponse,
        Some(PROGRESS_INTERVAL),
    )
    .await?;
    let report_due = later(backend.now().await?, PROGRESS_INTERVAL);
    fixture.clock().set(report_due)?;

    let stopped = applied(
        backend
            .resolve(of_attempt(
                ResolveReason::ProgressMissed,
                &attempt,
                Next::StopAndRetryAt(later(report_due, RETRY_AFTER)),
            ))
            .await?,
    )?;

    assert_eq!(
        retried_after(&stopped),
        Some(OutcomeCode::ResponderFailed),
        "an attempt that missed its progress report and stopped for a retry"
    );
    Ok(())
}

async fn a_branch_whose_attempt_is_lost_says_what_it_led_to_in_its_own_group<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for redelivers in [false, true] {
        let what = if redelivers {
            "a lost attempt of the eu branch with a redelivery"
        } else {
            "a lost attempt of the eu branch with a retry"
        };
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let mut time = Passing::new();
        let (call, _whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
        let lease_ends = later(backend.now().await?, ATTEMPT_LEASE_TTL);
        fixture.clock().set(lease_ends)?;
        let next = if redelivers {
            Next::Redeliver {
                span_id: attempt_span_id(),
                queue_expires_at: later(lease_ends, QUEUE_FOR),
            }
        } else {
            Next::RetryAt(later(lease_ends, RETRY_AFTER))
        };

        let moved = applied(
            backend
                .resolve(lost(&branch_attempt(call.call_id, "eu"), next))
                .await?,
        )?;

        assert_eq!(
            (moved.call.left, moved.call.entered),
            (CallState::Running, CallState::Running),
            "{what}: the call keeps running"
        );
        if redelivers {
            assert_led_to(what, &moved, &redelivery_in("eu"));
        } else {
            assert_eq!(
                retried_after(&moved),
                Some(OutcomeCode::ResponderLost),
                "{what}"
            );
        }
    }
    Ok(())
}
