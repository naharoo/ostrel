//! The call deadline and a pending outcome that is the end of another attempt: every party of the call is told
//! one terminal outcome, and a result a responder produced is never thrown away for `DEADLINE_EXCEEDED`.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::retrying::{
    ONE_MICROSECOND, TimedOut, branch_of, by_id, cancel_request, deadline_of, dispatch_attempt,
    lost, queue_expired,
};
use super::samples::{ATTEMPT_LEASE_TTL, earlier, later};
use super::scenarios::{app_error, call_outcome, ok_result, record_of};
use super::superseding::keyed_timed_out;
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::Backend;
use crate::types::{AttemptResult, CancelResult, Next, Transition};

const AFTER_THE_DEADLINE: Duration = Duration::from_secs(1);

/// How attempt 2 ends for good while attempt 1, which a timer stopped, is still stopping.
#[derive(Clone, Copy)]
pub(super) enum AnotherEnd {
    HandlerFailed,
    LeaseLost,
    RetryableErrorWithNoRetryLeft,
    /// The queue of attempt 2 expired before a responder claimed it; the code is the one the expiry decided.
    QueueExpired(OutcomeCode),
}

impl AnotherEnd {
    pub(super) const ALL: [Self; 5] = [
        Self::HandlerFailed,
        Self::LeaseLost,
        Self::RetryableErrorWithNoRetryLeft,
        Self::QueueExpired(OutcomeCode::Overloaded),
        Self::QueueExpired(OutcomeCode::NoResponders),
    ];
    pub(super) const NOT_PRODUCED: [Self; 4] = [
        Self::HandlerFailed,
        Self::LeaseLost,
        Self::QueueExpired(OutcomeCode::Overloaded),
        Self::QueueExpired(OutcomeCode::NoResponders),
    ];
    pub(super) const PRODUCED: [Self; 1] = [Self::RetryableErrorWithNoRetryLeft];

    pub(super) fn what(self) -> &'static str {
        match self {
            Self::HandlerFailed => "a handler that failed",
            Self::LeaseLost => "a lost lease",
            Self::RetryableErrorWithNoRetryLeft => "a retryable error with no retry left",
            Self::QueueExpired(OutcomeCode::Overloaded) => "a queue that expired as OVERLOADED",
            Self::QueueExpired(_) => "a queue that expired as NO_RESPONDERS",
        }
    }

    pub(super) fn code(self) -> OutcomeCode {
        match self {
            Self::HandlerFailed => OutcomeCode::ResponderFailed,
            Self::LeaseLost => OutcomeCode::ResponderLost,
            Self::RetryableErrorWithNoRetryLeft => OutcomeCode::AppError,
            Self::QueueExpired(code) => code,
        }
    }
}

/// How long attempt 2 waits in its queue before the queue expires.
pub(super) const QUEUE_WAIT: Duration = Duration::from_secs(5);

/// A call whose attempt 1 a timer stopped and whose attempt 2 ended with `end`: that end is the pending outcome,
/// the call's deadline is a minute after the start and the clock stands before it.
struct Standing {
    stopped: TimedOut,
    held: Outcome,
}

impl Standing {
    async fn with<B: Backend>(
        fixture: &ConformanceFixture<B>,
        end: AnotherEnd,
    ) -> Result<Self, ConformanceError> {
        let backend = fixture.backend();
        let stopped = keyed_timed_out(fixture).await?;
        if let AnotherEnd::QueueExpired(code) = end {
            stopped.set_clock_to(fixture, stopped.retry_at)?;
            let expires_at = later(stopped.retry_at, QUEUE_WAIT);
            let dispatched = backend
                .dispatch(&stopped.call_id(), dispatch_attempt(2, expires_at))
                .await?;
            assert!(
                matches!(dispatched, Transition::Applied(_)),
                "the retry dispatches the second attempt: {dispatched:?}"
            );
            stopped.set_clock_to(fixture, expires_at)?;
            let expired = backend
                .resolve(queue_expired(&stopped.second(), code, Next::Final))
                .await?;
            assert!(
                matches!(expired, Transition::Applied(_)),
                "the queue of the second attempt expires while the first still stops: {expired:?}"
            );
            let held = pending_of(fixture, &stopped.call_id()).await?;
            assert_eq!(
                held.code(),
                code,
                "the expiry of the queue of attempt 2 is the pending outcome while attempt 1 stops"
            );
            return Ok(Self { stopped, held });
        }
        let second = stopped.second_attempt_claimed(fixture).await?;
        match end {
            AnotherEnd::HandlerFailed => {
                backend
                    .complete(
                        &second.attempt_ref,
                        AttemptResult::Failed {
                            detail: "boom".to_owned(),
                            detail_code: "BOOM".to_owned(),
                        },
                        Next::Final,
                    )
                    .await?;
            }
            AnotherEnd::LeaseLost => {
                stopped.set_clock_to(fixture, later(stopped.retry_at, ATTEMPT_LEASE_TTL))?;
                backend
                    .resolve(lost(&second.attempt_ref, Next::Final))
                    .await?;
            }
            AnotherEnd::RetryableErrorWithNoRetryLeft => {
                backend
                    .complete(&second.attempt_ref, app_error(true), Next::Final)
                    .await?;
            }
            AnotherEnd::QueueExpired(_) => {}
        }
        let held = pending_of(fixture, &stopped.call_id()).await?;
        assert_eq!(
            held.code(),
            end.code(),
            "the end of attempt 2 by {} is the pending outcome while attempt 1 stops",
            end.what()
        );
        Ok(Self { stopped, held })
    }

    fn call_id(&self) -> CallId {
        self.stopped.call_id()
    }

    fn first(&self) -> AttemptRef {
        self.stopped.first()
    }

    fn deadline(&self) -> ostrel_values::Ts {
        self.stopped.running.call.deadline()
    }

    /// What the party of the call deadline is told.
    fn deadline_exceeded(&self) -> Outcome {
        call_outcome(
            self.call_id(),
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            2,
        )
    }

    async fn first_attempt_acknowledges<B: Backend>(
        &self,
        fixture: &ConformanceFixture<B>,
    ) -> Result<Option<Outcome>, ConformanceError> {
        fixture
            .backend()
            .complete(&self.first(), AttemptResult::Cancelled, Next::Final)
            .await?;
        Ok(record_of(fixture.backend(), &self.call_id()).await?.outcome)
    }
}

async fn pending_of<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call_id: &CallId,
) -> Result<Outcome, ConformanceError> {
    branch_of(fixture.backend(), call_id)
        .await?
        .pending_outcome
        .ok_or(ConformanceError::Setup {
            what: "the call holds a pending outcome",
        })
}

fn moment(
    deadline: ostrel_values::Ts,
    after_the_deadline: bool,
) -> (ostrel_values::Ts, &'static str) {
    if after_the_deadline {
        (later(deadline, AFTER_THE_DEADLINE), "after the deadline")
    } else {
        (deadline, "at the deadline instant")
    }
}

/// Reads the call in both orders of the two things that end it at the deadline: the reaper that applies the
/// deadline before the stopping attempt ends, and the end of the stopping attempt before the reaper ran. Both
/// must leave the pending outcome `expected` and complete the call with it.
async fn assert_both_orders_end_with<F: BackendFactory>(
    factory: &F,
    end: AnotherEnd,
    expected: impl Fn(&Standing) -> Outcome,
    why: &str,
) -> Result<(), ConformanceError> {
    for after_the_deadline in [false, true] {
        for reaper_first in [true, false] {
            let fixture = ConformanceFixture::new(factory).await?;
            let backend = fixture.backend();
            let standing = Standing::with(&fixture, end).await?;
            let (now, when) = moment(standing.deadline(), after_the_deadline);
            standing.stopped.set_clock_to(&fixture, now)?;
            let expected = expected(&standing);

            if reaper_first {
                assert!(
                    matches!(
                        backend.resolve(deadline_of(standing.call_id())).await?,
                        Transition::Applied(_)
                    ),
                    "the deadline applies {when}, with {} pending",
                    end.what()
                );
                assert_eq!(
                    pending_of(&fixture, &standing.call_id()).await?,
                    expected,
                    "the party of an earlier deadline reads, {when} after the deadline was applied, {why} ({})",
                    end.what()
                );
            }
            assert_eq!(
                standing.first_attempt_acknowledges(&fixture).await?,
                Some(expected),
                "the party of a later deadline reads the same outcome the call completes with {when}, {why} ({}, reaper first: {reaper_first})",
                end.what()
            );
        }
    }
    Ok(())
}

pub async fn f299_at_the_call_deadline_the_pending_end_of_another_attempt_that_is_no_result_becomes_deadline_exceeded<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::NOT_PRODUCED {
        assert_both_orders_end_with(
            factory,
            end,
            Standing::deadline_exceeded,
            "DEADLINE_EXCEEDED, the outcome the party of the call deadline is told",
        )
        .await?;
    }
    Ok(())
}

pub async fn f300_at_the_call_deadline_the_pending_end_of_another_attempt_that_is_a_produced_result_stays<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::PRODUCED {
        assert_both_orders_end_with(
            factory,
            end,
            |standing| standing.held.clone(),
            "the result the responder produced",
        )
        .await?;
    }
    Ok(())
}

pub async fn f301_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_completes_the_call_with_the_end_of_another_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::ALL {
        let fixture = ConformanceFixture::new(factory).await?;
        let standing = Standing::with(&fixture, end).await?;
        standing
            .stopped
            .set_clock_to(&fixture, earlier(standing.deadline(), ONE_MICROSECOND))?;

        assert_eq!(
            standing.first_attempt_acknowledges(&fixture).await?,
            Some(standing.held.clone()),
            "the end of the stopping attempt one microsecond before the deadline completes the call with {}",
            end.what()
        );
    }
    Ok(())
}

pub async fn f302_a_cancel_at_or_after_the_call_deadline_leaves_the_pending_end_of_another_attempt_as_the_deadline_decides<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::ALL {
        for after_the_deadline in [false, true] {
            let fixture = ConformanceFixture::new(factory).await?;
            let backend = fixture.backend();
            let standing = Standing::with(&fixture, end).await?;
            let (now, when) = moment(standing.deadline(), after_the_deadline);
            standing.stopped.set_clock_to(&fixture, now)?;
            let expected = if end.code() == OutcomeCode::AppError {
                standing.held.clone()
            } else {
                standing.deadline_exceeded()
            };

            assert!(
                matches!(
                    backend
                        .cancel(by_id(standing.call_id()), cancel_request())
                        .await?,
                    CancelResult::Stopping { .. }
                ),
                "the cancel {when} stops the call that is running on"
            );

            assert!(
                record_of(backend, &standing.call_id())
                    .await?
                    .cancel
                    .is_some(),
                "the cancel {when} is recorded"
            );
            assert_eq!(
                pending_of(&fixture, &standing.call_id()).await?,
                expected,
                "a cancel {when} leaves what the deadline decides over {}",
                end.what()
            );
            assert_eq!(
                standing.first_attempt_acknowledges(&fixture).await?,
                Some(expected),
                "the call completes with it after a cancel {when} over {}",
                end.what()
            );
        }
    }
    Ok(())
}

pub async fn f303_a_result_the_stopping_attempt_produces_after_the_call_deadline_wins_over_the_end_of_another_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::ALL {
        for (late, produced, code) in [
            (ok_result("late"), "an OK", OutcomeCode::Ok),
            (
                app_error(false),
                "a non-retryable declared error",
                OutcomeCode::AppError,
            ),
        ] {
            for reaper_first in [true, false] {
                let fixture = ConformanceFixture::new(factory).await?;
                let backend = fixture.backend();
                let standing = Standing::with(&fixture, end).await?;
                standing
                    .stopped
                    .set_clock_to(&fixture, later(standing.deadline(), AFTER_THE_DEADLINE))?;
                if reaper_first {
                    backend.resolve(deadline_of(standing.call_id())).await?;
                }

                backend
                    .complete(&standing.first(), late.clone(), Next::Final)
                    .await?;

                let outcome = record_of(backend, &standing.call_id()).await?.outcome;
                assert_eq!(
                    outcome.map(|outcome| (outcome.code(), outcome.executed())),
                    Some((code, Executed::Yes)),
                    "{produced} of the stopping attempt wins over {} (reaper first: {reaper_first})",
                    end.what()
                );
            }
        }
    }
    Ok(())
}

pub async fn f308_a_cancel_before_the_call_deadline_keeps_the_pending_end_of_another_attempt_and_the_deadline_applied_after_it_decides<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::ALL {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let standing = Standing::with(&fixture, end).await?;
        let expected = if end.code() == OutcomeCode::AppError {
            standing.held.clone()
        } else {
            standing.deadline_exceeded()
        };

        assert!(
            matches!(
                backend
                    .cancel(by_id(standing.call_id()), cancel_request())
                    .await?,
                CancelResult::Stopping { .. }
            ),
            "the cancel before the deadline stops the call that is running on"
        );
        assert_eq!(
            pending_of(&fixture, &standing.call_id()).await?,
            standing.held,
            "a cancel before the deadline keeps {} as the pending outcome",
            end.what()
        );

        standing
            .stopped
            .set_clock_to(&fixture, standing.deadline())?;
        assert!(
            matches!(
                backend.resolve(deadline_of(standing.call_id())).await?,
                Transition::Applied(_)
            ),
            "the deadline applies after the cancel, with {} pending",
            end.what()
        );
        assert_eq!(
            pending_of(&fixture, &standing.call_id()).await?,
            expected,
            "the deadline applied after the cancel decides over {}",
            end.what()
        );
        assert_eq!(
            standing.first_attempt_acknowledges(&fixture).await?,
            Some(expected),
            "the call completes with what the deadline decided after a cancel over {}",
            end.what()
        );
    }
    Ok(())
}

pub async fn f309_a_cancel_one_microsecond_before_the_call_deadline_leaves_the_end_of_the_stopping_attempt_to_complete_the_call_with_the_end_of_another_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::ALL {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let standing = Standing::with(&fixture, end).await?;
        standing
            .stopped
            .set_clock_to(&fixture, earlier(standing.deadline(), ONE_MICROSECOND))?;

        assert!(
            matches!(
                backend
                    .cancel(by_id(standing.call_id()), cancel_request())
                    .await?,
                CancelResult::Stopping { .. }
            ),
            "the cancel one microsecond before the deadline stops the call that is running on"
        );
        assert_eq!(
            pending_of(&fixture, &standing.call_id()).await?,
            standing.held,
            "the cancel keeps {} as the pending outcome",
            end.what()
        );
        assert_eq!(
            standing.first_attempt_acknowledges(&fixture).await?,
            Some(standing.held.clone()),
            "the end of the stopping attempt completes the call with {} after the cancel",
            end.what()
        );
    }
    Ok(())
}
