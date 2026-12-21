//! What the record says an ended attempt led to: an attempt whose end redelivered its invocation says so, by a
//! result or by a lost lease, in a unicast call and in a branch of a Broadcast, and an attempt that ended in a
//! retry, in the final outcome or not at all does not.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::move_identity::{
    Passing, accepted, applied, branch_attempt, broadcast_running, running,
};
use super::retrying::lost;
use super::samples::{ATTEMPT_LEASE_TTL, later, redelivery_until};
use super::scenarios::{app_error, ok_result, record_of};
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::Backend;
use crate::types::{CollectRule, Next};

const QUEUE_FOR: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(2);

/// Whether the record of the call of `attempt` says that attempt led to a redelivery, or `None` when it keeps no
/// such attempt.
async fn redelivered_by<B: Backend>(
    backend: &FaultyBackend<B>,
    attempt: &AttemptRef,
) -> Result<Option<bool>, ConformanceError> {
    let record = record_of(backend, &attempt.call_id).await?;
    Ok(record
        .branches
        .iter()
        .find(|branch| branch.branch == attempt.branch)
        .and_then(|branch| {
            branch
                .attempts
                .iter()
                .find(|recorded| recorded.attempt == attempt.attempt)
        })
        .map(|recorded| recorded.redelivered))
}

pub async fn f383_the_record_says_whether_the_end_of_an_attempt_led_to_a_redelivery<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_result_that_redelivers_says_so_and_sent_again_says_it_once(factory).await?;
    a_result_that_retries_or_ends_the_call_does_not_say_it(factory).await?;
    a_lost_lease_that_redelivers_says_so_and_one_that_retries_does_not(factory).await?;
    a_broadcast_branch_that_redelivers_says_so_and_its_sibling_does_not(factory).await
}

async fn a_result_that_redelivers_says_so_and_sent_again_says_it_once<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
    assert_eq!(
        redelivered_by(backend, &attempt).await?,
        Some(false),
        "an attempt still running"
    );
    let queue_expires_at = later(backend.now().await?, QUEUE_FOR);
    accepted(
        backend
            .complete(
                &attempt,
                app_error(true),
                redelivery_until(queue_expires_at),
            )
            .await?,
    )?;
    assert_eq!(
        redelivered_by(backend, &attempt).await?,
        Some(true),
        "a result that redelivered"
    );
    accepted(
        backend
            .complete(
                &attempt,
                app_error(true),
                redelivery_until(queue_expires_at),
            )
            .await?,
    )?;
    assert_eq!(
        redelivered_by(backend, &attempt).await?,
        Some(true),
        "the same result sent again"
    );
    Ok(())
}

async fn a_result_that_retries_or_ends_the_call_does_not_say_it<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (what, retries) in [("a result that retries", true), ("a final result", false)] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let (_call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
        let (result, next) = if retries {
            (
                app_error(true),
                Next::RetryAt(later(backend.now().await?, RETRY_AFTER)),
            )
        } else {
            (ok_result("done"), Next::Final)
        };
        accepted(backend.complete(&attempt, result, next).await?)?;
        assert_eq!(
            redelivered_by(backend, &attempt).await?,
            Some(false),
            "{what}"
        );
    }
    Ok(())
}

async fn a_lost_lease_that_redelivers_says_so_and_one_that_retries_does_not<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (what, redelivers) in [
        ("a loss with a redelivery", true),
        ("a loss with a retry", false),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let (_call, _whose, attempt) = running(&fixture, ExchangePattern::Channel).await?;
        let lease_ends = later(backend.now().await?, ATTEMPT_LEASE_TTL);
        fixture.clock().set(lease_ends)?;
        let next = if redelivers {
            redelivery_until(later(lease_ends, QUEUE_FOR))
        } else {
            Next::RetryAt(later(lease_ends, RETRY_AFTER))
        };
        applied(backend.resolve(lost(&attempt, next)).await?)?;
        assert_eq!(
            redelivered_by(backend, &attempt).await?,
            Some(redelivers),
            "{what}"
        );
    }
    Ok(())
}

async fn a_broadcast_branch_that_redelivers_says_so_and_its_sibling_does_not<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
    let (eu, us) = (
        branch_attempt(call.call_id, "eu"),
        branch_attempt(call.call_id, "us"),
    );
    time.on(&fixture).await?;
    let queue_expires_at = later(backend.now().await?, QUEUE_FOR);
    accepted(
        backend
            .complete(&us, app_error(true), redelivery_until(queue_expires_at))
            .await?,
    )?;
    assert_eq!(
        redelivered_by(backend, &us).await?,
        Some(true),
        "the branch that redelivered"
    );
    assert_eq!(
        redelivered_by(backend, &eu).await?,
        Some(false),
        "its sibling still running"
    );
    time.on(&fixture).await?;
    accepted(backend.complete(&eu, ok_result("eu"), Next::Final).await?)?;
    assert_eq!(
        redelivered_by(backend, &eu).await?,
        Some(false),
        "its sibling that ended"
    );
    assert_eq!(
        redelivered_by(backend, &us).await?,
        Some(true),
        "the branch that redelivered, once the call has moved on"
    );
    Ok(())
}
