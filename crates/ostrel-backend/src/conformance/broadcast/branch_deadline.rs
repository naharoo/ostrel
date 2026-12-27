//! The call deadline and the pending end of another attempt of one branch of a Broadcast: the branch is told the
//! outcome the call deadline decides, and a result its responder produced is never thrown away for it.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::Ts;

use super::{
    Fleet, SECOND, app_error, branch, broadcast_call, conformance_start, deadline_of, earlier,
    later, of_branch, queue_expired, retry_branch, start_call, timed_out,
};
use crate::Backend;
use crate::conformance::deadline_pending::{AnotherEnd, QUEUE_WAIT};
use crate::conformance::retrying::{ONE_MICROSECOND, lost};
use crate::conformance::samples::ATTEMPT_LEASE_TTL;
use crate::conformance::scenarios::ok_result;
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::types::{AttemptResult, CollectRule, Next, Transition};

const AFTER_THE_DEADLINE: Duration = SECOND;

/// A Broadcast to `eu` and `us` whose branch of `eu` has attempt 1 stopping, since a timer stopped it, and whose
/// attempt 2 ended with `end`: that end is the pending outcome of the branch. The branch of `us` has its result.
struct Standing {
    fleet: Fleet,
    held: Outcome,
    retry_at: Ts,
}

impl Standing {
    async fn with<B: Backend>(
        fixture: &ConformanceFixture<B>,
        end: AnotherEnd,
    ) -> Result<Self, ConformanceError> {
        let backend = fixture.backend();
        let mut call = broadcast_call(conformance_start());
        if let Some(policy) = call.record.policy.as_mut() {
            policy.attempt_timeout_ms = Some(10_000);
        }
        call.record.stop_grace_ms = 0;
        let fleet = start_call(fixture, call, &["eu", "us"], CollectRule::All).await?;
        fleet.claim_all(backend, &["eu", "us"]).await?;
        fleet.finish(backend, "us", ok_result("a")).await?;
        fixture
            .clock()
            .set(later(conformance_start(), 10 * SECOND))?;
        let retry_at = later(conformance_start(), 12 * SECOND);
        let stopped = backend
            .resolve(timed_out(
                &fleet.attempt("eu", 1),
                Next::StopAndRetryAt(retry_at),
            ))
            .await?;
        assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
        fixture.clock().set(retry_at)?;
        let queue_expires_at = match end {
            AnotherEnd::QueueExpired(_) => later(retry_at, QUEUE_WAIT),
            AnotherEnd::HandlerFailed
            | AnotherEnd::LeaseLost
            | AnotherEnd::RetryableErrorWithNoRetryLeft => fleet.call.deadline(),
        };
        let dispatched = backend
            .dispatch(&fleet.call_id(), retry_branch("eu", 2, queue_expires_at))
            .await?;
        assert!(
            matches!(dispatched, Transition::Applied(_)),
            "the retry dispatches the second attempt of the branch: {dispatched:?}"
        );
        let second = fleet.attempt("eu", 2);
        match end {
            AnotherEnd::QueueExpired(code) => {
                fixture.clock().set(queue_expires_at)?;
                let expired = backend
                    .resolve(queue_expired(&second, code, Next::Final))
                    .await?;
                assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
            }
            AnotherEnd::HandlerFailed => {
                fleet.claim(backend, "eu", "second").await?;
                backend
                    .complete(
                        &second,
                        AttemptResult::Failed {
                            detail: "boom".to_owned(),
                            detail_code: "BOOM".to_owned(),
                        },
                        Next::Final,
                    )
                    .await?;
            }
            AnotherEnd::LeaseLost => {
                fleet.claim(backend, "eu", "second").await?;
                fixture.clock().set(later(retry_at, ATTEMPT_LEASE_TTL))?;
                backend.resolve(lost(&second, Next::Final)).await?;
            }
            AnotherEnd::RetryableErrorWithNoRetryLeft => {
                fleet.claim(backend, "eu", "second").await?;
                backend
                    .complete(&second, app_error(true), Next::Final)
                    .await?;
            }
        }
        let record = fleet.record(backend).await?;
        let held =
            branch(&record, "eu")?
                .pending_outcome
                .clone()
                .ok_or(ConformanceError::Setup {
                    what: "the branch holds a pending outcome",
                })?;
        assert_eq!(
            held.code(),
            end.code(),
            "the end of attempt 2 by {} is the pending outcome of the branch while attempt 1 stops",
            end.what()
        );
        Ok(Self {
            fleet,
            held,
            retry_at,
        })
    }

    fn deadline_exceeded(&self) -> Outcome {
        of_branch(
            self.fleet.call_id(),
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            2,
        )
    }

    async fn pending<B: Backend>(
        &self,
        fixture: &ConformanceFixture<B>,
    ) -> Result<Option<Outcome>, ConformanceError> {
        let record = self.fleet.record(fixture.backend()).await?;
        Ok(branch(&record, "eu")?.pending_outcome.clone())
    }

    /// The outcome of the branch once the stopping attempt 1 acknowledges.
    async fn outcome_after_the_stopping_attempt_ends<B: Backend>(
        &self,
        fixture: &ConformanceFixture<B>,
    ) -> Result<Option<Outcome>, ConformanceError> {
        let backend = fixture.backend();
        self.fleet
            .finish(backend, "eu", AttemptResult::Cancelled)
            .await?;
        let record = self.fleet.record(backend).await?;
        Ok(branch(&record, "eu")?.outcome.clone())
    }
}

/// Reads the branch in both orders of the two things that end it at the deadline: the reaper that applies the
/// deadline before the stopping attempt ends, and the end of the stopping attempt before the reaper ran. Both
/// must leave the pending outcome `expected` and end the branch with it.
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
            let deadline = standing.fleet.call.deadline();
            let (now, when) = if after_the_deadline {
                (later(deadline, AFTER_THE_DEADLINE), "after the deadline")
            } else {
                (deadline, "at the deadline instant")
            };
            fixture.clock().set(now)?;
            let expected = expected(&standing);

            if reaper_first {
                assert!(
                    matches!(
                        backend
                            .resolve(deadline_of(standing.fleet.call_id()))
                            .await?,
                        Transition::Applied(_)
                    ),
                    "the deadline applies {when}, with {} pending on a branch",
                    end.what()
                );
                assert_eq!(
                    standing.pending(&fixture).await?,
                    Some(expected.clone()),
                    "the pending outcome of the branch is, {when} after the deadline was applied, {why} ({})",
                    end.what()
                );
            }
            assert_eq!(
                standing
                    .outcome_after_the_stopping_attempt_ends(&fixture)
                    .await?,
                Some(expected),
                "the branch ends with {why} {when} ({}, reaper first: {reaper_first})",
                end.what()
            );
        }
    }
    Ok(())
}

pub async fn f316_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_no_result_becomes_deadline_exceeded<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::NOT_PRODUCED {
        assert_both_orders_end_with(
            factory,
            end,
            Standing::deadline_exceeded,
            "DEADLINE_EXCEEDED",
        )
        .await?;
    }
    Ok(())
}

pub async fn f317_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_a_produced_result_stays<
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

pub async fn f318_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_ends_the_branch_with_the_end_of_another_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for end in AnotherEnd::ALL {
        let fixture = ConformanceFixture::new(factory).await?;
        let standing = Standing::with(&fixture, end).await?;
        fixture
            .clock()
            .set(earlier(standing.fleet.call.deadline(), ONE_MICROSECOND))?;

        assert_eq!(
            standing
                .outcome_after_the_stopping_attempt_ends(&fixture)
                .await?,
            Some(standing.held.clone()),
            "the end of the stopping attempt one microsecond before the deadline ends the branch with {}",
            end.what()
        );
        assert!(
            standing.retry_at < standing.fleet.call.deadline(),
            "the retry was before the deadline"
        );
    }
    Ok(())
}
