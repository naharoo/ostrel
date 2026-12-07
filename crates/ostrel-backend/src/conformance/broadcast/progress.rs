//! The progress report a Broadcast's record holds: the one most recently made by any of its branches.

use ostrel_proto::ostrel::gateway::v1::Progress;

use super::{Fleet, start};
use crate::Backend;
use crate::conformance::samples::ATTEMPT_LEASE_TTL;
use crate::conformance::scenarios::ok_result;
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{AttemptProgress, CollectRule};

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
    let responder = fleet.responder(group)?;
    backend
        .progress(&[AttemptProgress {
            attempt_ref: fleet.attempt(group, 1),
            session_id: responder.session_id.clone(),
            node_id: responder.node_id,
            lease_ttl: ATTEMPT_LEASE_TTL,
            progress,
        }])
        .await?;
    Ok(())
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
