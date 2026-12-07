//! The progress report a Broadcast's record holds: the one most recently made by any of its branches.

use ostrel_proto::ostrel::gateway::v1::Progress;

use super::{
    BACKOFF, Fleet, app_error, by_id, cancel_request, claim_one, conformance_start, later,
    retry_branch, start,
};
use crate::Backend;
use crate::conformance::samples::ATTEMPT_LEASE_TTL;
use crate::conformance::scenarios::ok_result;
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{AttemptProgress, AttemptState, CollectRule, Next};

fn report_of(percent: u32) -> Progress {
    Progress {
        percent: Some(percent),
        message: format!("{percent}% done"),
        at: None,
    }
}

async fn heartbeat_of<B: Backend>(
    backend: &FaultyBackend<B>,
    fleet: &Fleet,
    group: &str,
    progress: Option<Progress>,
) -> Result<(), ConformanceError> {
    heartbeat_of_attempt(backend, fleet, group, 1, progress)
        .await
        .map(|_state| ())
}

/// The heartbeat of one attempt of a branch, and the state the Backend answers it with.
async fn heartbeat_of_attempt<B: Backend>(
    backend: &FaultyBackend<B>,
    fleet: &Fleet,
    group: &str,
    attempt: u32,
    progress: Option<Progress>,
) -> Result<AttemptState, ConformanceError> {
    let responder = fleet.responder(group)?;
    let mut states = backend
        .progress(&[AttemptProgress {
            attempt_ref: fleet.attempt(group, attempt),
            session_id: responder.session_id.clone(),
            node_id: responder.node_id,
            lease_ttl: ATTEMPT_LEASE_TTL,
            progress,
        }])
        .await?;
    states.pop().ok_or(ConformanceError::Setup {
        what: "the Backend answers a heartbeat with a state",
    })
}

pub async fn f239_the_progress_a_broadcast_records_is_the_latest_report_of_any_of_its_branches<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        None,
        "no branch has reported"
    );

    heartbeat_of(backend, &fleet, "eu", Some(report_of(10))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(10)),
        "the first branch's report"
    );
    heartbeat_of(backend, &fleet, "us", Some(report_of(20))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(20)),
        "a report of another branch replaces it"
    );
    heartbeat_of(backend, &fleet, "eu", Some(report_of(30))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(30)),
        "and the first branch's next report replaces that, whichever branch made the one before"
    );
    heartbeat_of(backend, &fleet, "us", None).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(30)),
        "a heartbeat with no report leaves the latest report where it was"
    );

    fleet.finish(backend, "eu", ok_result("e")).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(30)),
        "the end of the branch that made the latest report keeps it on the call"
    );
    Ok(())
}

pub async fn f240_a_branch_that_retries_keeps_the_report_it_made_until_its_new_attempt_reports<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    heartbeat_of(backend, &fleet, "eu", Some(report_of(10))).await?;
    let retry_at = later(conformance_start(), BACKOFF);

    backend
        .complete(
            &fleet.attempt("eu", 1),
            app_error(true),
            Next::RetryAt(retry_at),
        )
        .await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(10)),
        "the attempt that made the report ended for a retry, and the report stays while the branch backs off"
    );

    fixture.clock().set(retry_at)?;
    backend
        .dispatch(&fleet.call_id(), retry_branch("eu", 2, fleet.call.deadline))
        .await?;
    claim_one(
        backend,
        fleet.responder("eu")?,
        "eu-second",
        ATTEMPT_LEASE_TTL,
    )
    .await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(10)),
        "and while the retry runs without a report of its own"
    );
    heartbeat_of_attempt(backend, &fleet, "eu", 2, None).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(10)),
        "a heartbeat of the new attempt without a report leaves it"
    );

    heartbeat_of_attempt(backend, &fleet, "eu", 2, Some(report_of(40))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(40)),
        "the new attempt's report replaces it"
    );
    Ok(())
}

pub async fn f241_a_stopping_attempt_and_a_branch_the_decision_stopped_still_report_and_an_ended_attempt_does_not<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    backend
        .cancel(by_id(fleet.call_id()), cancel_request())
        .await?;
    let state = heartbeat_of_attempt(backend, &fleet, "eu", 1, Some(report_of(10))).await?;
    assert_eq!(
        state,
        AttemptState::CancelRequested {
            reason: cancel_request().reason
        },
        "the heartbeat of a stopping attempt is answered with its stop"
    );
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(10)),
        "a stopping attempt still reports"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::FirstOk).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let state = heartbeat_of_attempt(backend, &fleet, "us", 1, Some(report_of(20))).await?;
    assert_eq!(
        state,
        AttemptState::CancelRequested {
            reason: "COLLECT_SATISFIED".to_owned()
        },
        "the branch the decision stopped is told so"
    );
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(20)),
        "so does a branch the decision stopped, though the call is decided"
    );

    fleet.finish(backend, "us", ok_result("late")).await?;
    let state = heartbeat_of_attempt(backend, &fleet, "us", 1, Some(report_of(30))).await?;
    assert_eq!(
        state,
        AttemptState::Gone,
        "the attempt of an ended branch is gone"
    );
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(report_of(20)),
        "a report of an attempt whose branch ended is refused: the call keeps the one it had"
    );
    Ok(())
}
