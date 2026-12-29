//! A result that wins a branch of a Broadcast names, in its move, the live attempts of that branch it superseded,
//! so each is described and counted like an attempt that ended of its own accord.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Executed, OutcomeCode};

use super::broadcast::{broadcast_to, retry_branch};
use super::move_identity::{
    ATTEMPT_TIMEOUT, Passing, accepted, admitted, applied, branch_attempt, invoices, responder_in,
};
use super::retrying::{attempt_of_moved, claim_one, number, timed_out};
use super::samples::{ATTEMPT_LEASE_TTL, later};
use super::scenarios::{attempt_outcome, ok_result};
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::Backend;
use crate::types::{AttemptPhase, CollectRule, Next};

const RETRY_AFTER: Duration = Duration::from_secs(2);
const QUEUE_FOR: Duration = Duration::from_secs(30);

pub async fn f385_a_result_that_wins_a_branch_names_the_live_attempts_of_the_branch_it_superseded<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = admitted(&fixture, ExchangePattern::StreamRequest, true).await?;
    let eu = responder_in(backend, "eu", "eu").await?;
    let us = responder_in(backend, "us", "us").await?;
    time.on(&fixture).await?;
    backend
        .dispatch(
            &call.call_id,
            broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline()),
        )
        .await?;
    time.on(&fixture).await?;
    claim_one(backend, &eu, "claim-eu", ATTEMPT_LEASE_TTL).await?;
    claim_one(backend, &us, "claim-us", ATTEMPT_LEASE_TTL).await?;
    let first_us = branch_attempt(call.call_id, "us");

    fixture
        .clock()
        .set(later(backend.now().await?, ATTEMPT_TIMEOUT))?;
    let retry_at = later(backend.now().await?, RETRY_AFTER);
    applied(
        backend
            .resolve(timed_out(&first_us, Next::StopAndRetryAt(retry_at)))
            .await?,
    )?;
    fixture.clock().set(retry_at)?;
    let queue_expires_at = later(retry_at, QUEUE_FOR);
    backend
        .dispatch(&call.call_id, retry_branch("us", 2, queue_expires_at))
        .await?;
    claim_one(backend, &us, "claim-of-the-retry", ATTEMPT_LEASE_TTL).await?;
    let second_us = AttemptRef {
        attempt: number(2),
        ..first_us.clone()
    };

    let moved = accepted(
        backend
            .complete(&first_us, ok_result("late"), Next::Final)
            .await?,
    )?;

    assert_eq!(
        moved.attempts,
        vec![
            attempt_of_moved(
                invoices(),
                &first_us,
                AttemptPhase::Stopping,
                AttemptPhase::Ended,
                Some(attempt_outcome(OutcomeCode::Ok, Executed::Yes)),
            ),
            attempt_of_moved(
                invoices(),
                &second_us,
                AttemptPhase::Running,
                AttemptPhase::Ended,
                Some(attempt_outcome(OutcomeCode::Cancelled, Executed::Unknown)),
            ),
        ],
        "the late result of the stopped attempt wins the branch and supersedes its running retry"
    );
    Ok(())
}
