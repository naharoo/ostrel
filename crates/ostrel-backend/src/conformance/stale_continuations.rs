//! A continuation the core decided from a read of the call is applied only if the attempt is still the running
//! current one of a call with no pending outcome and no cancel, and otherwise ends the attempt alone.

use std::time::Duration;

use ostrel_proto::identifiers::{AttemptRef, CallId};
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::faulty_backend::FaultyBackend;
use super::retrying::{
    SHORT_LEASE, attempt_of, branch_of, by_id, cancel_request, deadline_of, lost, plain_call,
    run_leased, timed_out, timed_out_for_retry,
};
use super::samples::later;
use super::scenarios::{app_error, record_of};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{CallState, Next};

const GRACE: Duration = Duration::from_secs(5);
const MINUTE: Duration = Duration::from_secs(60);
const PAST_LEASE_AND_TIMEOUT: Duration = Duration::from_secs(11);
const BACKOFF: Duration = Duration::from_secs(2);

/// What a branch counts after a continuation that must not have been applied.
#[derive(Debug, PartialEq, Eq)]
struct Standing {
    state: CallState,
    current_attempt: u32,
    retries: u32,
    redeliveries: u32,
}

async fn standing_of<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
) -> Result<Standing, ConformanceError> {
    let branch = branch_of(backend, call_id).await?;
    Ok(Standing {
        state: branch.state,
        current_attempt: branch.current_attempt.get(),
        retries: branch.retries,
        redeliveries: branch.redeliveries,
    })
}

async fn outcome_code<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
) -> Result<Option<i32>, ConformanceError> {
    Ok(record_of(backend, call_id)
        .await?
        .outcome
        .map(|outcome| outcome.code))
}

pub async fn f190_a_continuation_decided_on_a_stale_read_ends_the_attempt_alone<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for stopped_by in [Stopped::Cancel, Stopped::Deadline] {
        for continuation in Continuation::ALL {
            a_stopping_attempt_of_a_call_that_is_ending(factory, stopped_by, continuation).await?;
        }
    }
    for continuation in Continuation::ALL {
        a_non_current_attempt(factory, continuation).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum Stopped {
    Cancel,
    Deadline,
}

impl Stopped {
    fn code(self) -> OutcomeCode {
        match self {
            Self::Cancel => OutcomeCode::Cancelled,
            Self::Deadline => OutcomeCode::DeadlineExceeded,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Continuation {
    RetryOfAResult,
    RedeliveryOfALostLease,
    StopAndRetryOfATimeout,
}

impl Continuation {
    const ALL: [Self; 3] = [
        Self::RetryOfAResult,
        Self::RedeliveryOfALostLease,
        Self::StopAndRetryOfATimeout,
    ];

    /// Sends the continuation for `attempt` and says whether it ends that attempt.
    async fn send<B: Backend>(
        self,
        backend: &B,
        attempt: &AttemptRef,
        deadline: ostrel_proto::identifiers::Ts,
    ) -> Result<bool, ConformanceError> {
        let at = later(conformance_start(), BACKOFF);
        match self {
            Self::RetryOfAResult => {
                backend
                    .complete(attempt, app_error(true), Next::RetryAt(at))
                    .await?;
                Ok(true)
            }
            Self::RedeliveryOfALostLease => {
                backend
                    .resolve(lost(
                        attempt,
                        Next::Redeliver {
                            queue_expires_at: deadline,
                        },
                    ))
                    .await?;
                Ok(true)
            }
            Self::StopAndRetryOfATimeout => {
                backend
                    .resolve(timed_out(attempt, Next::StopAndRetryAt(at)))
                    .await?;
                Ok(false)
            }
        }
    }
}

async fn a_stopping_attempt_of_a_call_that_is_ending<F: BackendFactory>(
    factory: &F,
    stopped_by: Stopped,
    continuation: Continuation,
) -> Result<(), ConformanceError> {
    let what = format!("{continuation:?} of an attempt stopped by {stopped_by:?}");
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = plain_call(backend).await?;
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(10_000);
    }
    let running = run_leased(&fixture, call, SHORT_LEASE).await?;
    let call_id = running.call_id();
    match stopped_by {
        Stopped::Cancel => {
            backend.cancel(by_id(call_id), cancel_request()).await?;
            fixture
                .clock()
                .set(later(conformance_start(), PAST_LEASE_AND_TIMEOUT))?;
        }
        Stopped::Deadline => {
            fixture.clock().set(running.call.deadline)?;
            backend.resolve(deadline_of(call_id)).await?;
        }
    }
    let ends_the_attempt = continuation
        .send(backend, &running.attempt(), running.call.deadline)
        .await?;
    let standing = standing_of(backend, &call_id).await?;
    assert_eq!(
        (
            standing.retries,
            standing.redeliveries,
            standing.current_attempt
        ),
        (0, 0, 1),
        "{what}: no retry and no redelivery is made"
    );
    assert_ne!(standing.state, CallState::Backoff, "{what}");
    assert_ne!(standing.state, CallState::Queued, "{what}");
    if ends_the_attempt {
        assert_eq!(
            outcome_code(backend, &call_id).await?,
            Some(i32::from(stopped_by.code())),
            "{what}: the pending outcome becomes final when no live attempt remains"
        );
    } else {
        assert_eq!(
            standing.state,
            CallState::Running,
            "{what}: the attempt is still stopping"
        );
        backend
            .resolve(lost(
                &running.attempt(),
                Next::RetryAt(later(conformance_start(), BACKOFF)),
            ))
            .await?;
        let ended = standing_of(backend, &call_id).await?;
        assert_eq!(
            (ended.state, ended.retries, ended.redeliveries),
            (CallState::Completed, 0, 0),
            "{what}: the call ends when the stopping attempt does, not in BACKOFF"
        );
        assert_eq!(
            outcome_code(backend, &call_id).await?,
            Some(i32::from(stopped_by.code())),
            "{what}: the pending outcome is the call's outcome"
        );
    }
    Ok(())
}

async fn a_non_current_attempt<F: BackendFactory>(
    factory: &F,
    continuation: Continuation,
) -> Result<(), ConformanceError> {
    let what = format!("{continuation:?} of a non-current attempt");
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    let stopped = timed_out_for_retry(&fixture, call, GRACE, MINUTE, BACKOFF).await?;
    let call_id = stopped.call_id();
    stopped.second_attempt_claimed(&fixture).await?;
    let before = branch_of(backend, &call_id).await?;
    let first_lease_ends = attempt_of(&before, 1)
        .map(|first| first.lease_expires_at)
        .ok_or(ConformanceError::Setup {
            what: "the first attempt is recorded",
        })?;
    let second_lease_ends = attempt_of(&before, 2)
        .map(|second| second.lease_expires_at)
        .ok_or(ConformanceError::Setup {
            what: "the second attempt is recorded",
        })?;
    assert!(
        first_lease_ends < second_lease_ends,
        "{what}: the first lease ends while the second still runs"
    );
    fixture.clock().set(first_lease_ends)?;
    let before = standing_of(backend, &call_id).await?;
    let ends_the_attempt = continuation
        .send(backend, &stopped.first(), stopped.running.call.deadline)
        .await?;
    assert_eq!(
        standing_of(backend, &call_id).await?,
        before,
        "{what}: the current attempt, its retries and its redeliveries are untouched"
    );
    assert_eq!(
        outcome_code(backend, &call_id).await?,
        None,
        "{what}: the call runs on"
    );
    let after = branch_of(backend, &call_id).await?;
    let first_ended = attempt_of(&after, 1).is_some_and(|first| first.ended_at.is_some());
    let second_ended = attempt_of(&after, 2).is_some_and(|second| second.ended_at.is_some());
    assert_eq!(
        (first_ended, second_ended),
        (ends_the_attempt, false),
        "{what}: the stale attempt ends alone and the current one keeps running"
    );
    Ok(())
}
