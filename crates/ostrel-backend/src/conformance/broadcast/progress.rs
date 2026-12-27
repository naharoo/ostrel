//! The progress report a Broadcast's record holds: the one most recently made by any of its branches.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::ostrel::gateway::v1::Progress;
use ostrel_values::Ts;

use super::super::event_stream::assert_silent;
use super::super::events::next_event;
use super::{
    BACKOFF, Fleet, app_error, by_id, cancel_request, claim_one, conformance_start, later,
    retry_branch, start,
};
use crate::Backend;
use crate::conformance::samples::{ATTEMPT_LEASE_TTL, report_id, stamped};
use crate::conformance::scenarios::ok_result;
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{
    AttemptProgress, AttemptState, CallState, Channel, CollectRule, Event, Next, ReportedProgress,
    StreamDirection, StreamRef,
};

fn report_of(percent: u32) -> ReportedProgress {
    ReportedProgress {
        id: report_id(u64::from(percent) + 1),
        progress: Progress {
            percent: Some(percent),
            message: format!("{percent}% done"),
            at: None,
        },
    }
}

/// The report of `percent` as the call's record holds it once the Backend recorded it at `at`.
fn recorded(percent: u32, at: Ts) -> Progress {
    stamped(&report_of(percent), at)
}

async fn heartbeat_of<B: Backend>(
    backend: &FaultyBackend<B>,
    fleet: &Fleet,
    group: &str,
    progress: Option<ReportedProgress>,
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
    progress: Option<ReportedProgress>,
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

    let eu_first_at = fixture.clock().advance(Duration::from_secs(1))?;
    heartbeat_of(backend, &fleet, "eu", Some(report_of(10))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(10, eu_first_at)),
        "the first branch's report, with the time of its own recording"
    );
    let us_at = fixture.clock().advance(Duration::from_secs(2))?;
    heartbeat_of(backend, &fleet, "us", Some(report_of(20))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(20, us_at)),
        "a report of another branch replaces it and carries its own time"
    );
    let eu_next_at = fixture.clock().advance(Duration::from_secs(4))?;
    heartbeat_of(backend, &fleet, "eu", Some(report_of(30))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(30, eu_next_at)),
        "and the first branch's next report replaces that, whichever branch made the one before"
    );
    fixture.clock().advance(Duration::from_secs(8))?;
    heartbeat_of(backend, &fleet, "us", None).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(30, eu_next_at)),
        "a heartbeat with no report leaves the latest report and its time where they were"
    );

    fleet.finish(backend, "eu", ok_result("e")).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(30, eu_next_at)),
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
        Some(recorded(10, conformance_start())),
        "the attempt that made the report ended for a retry, and the report stays while the branch backs off"
    );

    fixture.clock().set(retry_at)?;
    backend
        .dispatch(
            &fleet.call_id(),
            retry_branch("eu", 2, fleet.call.deadline()),
        )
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
        Some(recorded(10, conformance_start())),
        "and while the retry runs without a report of its own"
    );
    heartbeat_of_attempt(backend, &fleet, "eu", 2, None).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(10, conformance_start())),
        "a heartbeat of the new attempt without a report leaves it"
    );

    heartbeat_of_attempt(backend, &fleet, "eu", 2, Some(report_of(40))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(40, retry_at)),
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
    let stopping_at = fixture.clock().advance(Duration::from_secs(3))?;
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
        Some(recorded(10, stopping_at)),
        "a stopping attempt still reports"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::FirstOk).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let stopped_at = fixture.clock().advance(Duration::from_secs(5))?;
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
        Some(recorded(20, stopped_at)),
        "so does a branch the decision stopped, though the call is decided"
    );

    fleet.finish(backend, "us", ok_result("late")).await?;
    fixture.clock().advance(Duration::from_secs(7))?;
    let state = heartbeat_of_attempt(backend, &fleet, "us", 1, Some(report_of(30))).await?;
    assert_eq!(
        state,
        AttemptState::Gone,
        "the attempt of an ended branch is gone"
    );
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(20, stopped_at)),
        "a report of an attempt whose branch ended is refused: the call keeps the one it had"
    );
    Ok(())
}

/// One heartbeat entry of `group`'s first attempt.
fn entry_of(
    fleet: &Fleet,
    group: &str,
    progress: Option<ReportedProgress>,
) -> Result<AttemptProgress, ConformanceError> {
    let responder = fleet.responder(group)?;
    Ok(AttemptProgress {
        attempt_ref: fleet.attempt(group, 1),
        session_id: responder.session_id.clone(),
        node_id: responder.node_id,
        lease_ttl: ATTEMPT_LEASE_TTL,
        progress,
    })
}

pub async fn f243_one_progress_call_announces_a_call_once_however_many_of_its_branches_reported<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    let id = fleet.call_id();
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;

    backend
        .progress(&[
            entry_of(&fleet, "eu", Some(report_of(10)))?,
            entry_of(&fleet, "us", Some(report_of(20)))?,
            entry_of(&fleet, "ap", None)?,
        ])
        .await?;
    assert_eq!(
        next_event(&mut events).await?,
        Event::CallChanged {
            call_id: id,
            state: CallState::Running,
        },
        "the reports of one heartbeat announce the call"
    );
    assert_silent(
        backend,
        Channel::Call(id),
        &mut events,
        "two branches reporting in one progress call announce the call once, not once per report",
    )
    .await?;

    backend
        .progress(&[entry_of(&fleet, "eu", None)?, entry_of(&fleet, "us", None)?])
        .await?;
    assert_silent(
        backend,
        Channel::Call(id),
        &mut events,
        "a heartbeat that reports nothing announces nothing",
    )
    .await?;

    backend
        .progress(&[
            entry_of(&fleet, "ap", Some(report_of(30)))?,
            entry_of(&fleet, "eu", None)?,
        ])
        .await?;
    assert_eq!(
        next_event(&mut events).await?,
        Event::CallChanged {
            call_id: id,
            state: CallState::Running,
        },
        "one report among entries without one announces the call"
    );
    assert_silent(backend, Channel::Call(id), &mut events, "and once").await?;
    Ok(())
}

pub async fn f244_the_events_of_a_channel_arrive_in_the_order_their_publishing_calls_returned<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu"]).await?;
    let id = fleet.call_id();
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;

    for percent in [10, 20, 30] {
        heartbeat_of(backend, &fleet, "eu", Some(report_of(percent))).await?;
    }
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let sentinel = Event::StreamActivity {
        stream: StreamRef {
            call_id: id,
            direction: StreamDirection::Up,
        },
    };
    backend.notify(Channel::Call(id), sentinel.clone()).await?;

    let running = Event::CallChanged {
        call_id: id,
        state: CallState::Running,
    };
    let completed = Event::CallChanged {
        call_id: id,
        state: CallState::Completed,
    };
    let mut received = Vec::new();
    for _ in 0..5 {
        received.push(next_event(&mut events).await?);
    }
    assert_eq!(
        received,
        vec![
            running.clone(),
            running.clone(),
            running,
            completed,
            sentinel
        ],
        "the events of a channel are delivered in the order of the calls that published them, and a notify made \
         after those calls returned comes after every event they published"
    );
    Ok(())
}

pub async fn f280_the_branches_of_a_broadcast_that_report_with_one_id_make_two_reports<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;

    let eu_at = fixture.clock().advance(Duration::from_secs(1))?;
    heartbeat_of(backend, &fleet, "eu", Some(report_of(40))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(40, eu_at)),
        "the first branch's report"
    );
    let us_at = fixture.clock().advance(Duration::from_secs(2))?;
    heartbeat_of(backend, &fleet, "us", Some(report_of(40))).await?;
    assert_eq!(
        fleet.record(backend).await?.progress,
        Some(recorded(40, us_at)),
        "the same id from another branch is another report, recorded with the later time"
    );
    Ok(())
}
