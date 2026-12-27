//! The time of a progress report: the Backend's own, as it records the report.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::ostrel::gateway::v1::Progress;
use ostrel_values::Ts;

use super::progress::{attempt_records, claimed_on, heartbeat, report_numbered};
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, later, new_call, op, span_id, stamped, unicast_attempt,
};
use super::scenarios::{app_error, call_with_timers, entries_due_for, ok_result, record_of, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{AttemptState, CallState, Channel, Event, ExpiryKind, ExpirySubject, Next};

const PROGRESS_INTERVAL_MS: u64 = 10_000;

fn create() -> ostrel_gateway_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

pub async fn f260_a_progress_report_is_stamped_with_the_time_the_backend_records_it_and_no_other<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let attempt = running.attempt();
    let node = running.responder.node_id;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        None,
        "no report, no time"
    );

    let recorded_at = fixture.clock().advance(Duration::from_secs(7))?;
    let mut sent = report_numbered(claimed_on(&attempt, node), 40, 1);
    if let Some(report) = &mut sent.progress {
        report.progress.at = Some(Ts::UNIX_EPOCH.into());
    }
    assert_eq!(
        backend.progress(std::slice::from_ref(&sent)).await?,
        vec![AttemptState::Running]
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        sent.progress
            .as_ref()
            .map(|report| stamped(report, recorded_at)),
        "the record holds the Backend's time of the recording, not the time the entry carried"
    );

    fixture.clock().advance(Duration::from_secs(3))?;
    backend.progress(&[claimed_on(&attempt, node)]).await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        sent.progress
            .as_ref()
            .map(|report| stamped(report, recorded_at)),
        "a heartbeat with no report leaves the report and its time where they were"
    );
    Ok(())
}

pub async fn f261_two_reports_of_equal_content_are_two_reports_and_the_later_has_the_later_time<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let attempt = running.attempt();
    let node = running.responder.node_id;
    let first = report_numbered(claimed_on(&attempt, node), 40, 1);
    let second = report_numbered(claimed_on(&attempt, node), 40, 2);

    let first_at = fixture.clock().advance(Duration::from_secs(2))?;
    backend.progress(std::slice::from_ref(&first)).await?;
    let second_at = fixture.clock().advance(Duration::from_secs(5))?;
    backend.progress(std::slice::from_ref(&second)).await?;

    let reported = second
        .progress
        .as_ref()
        .map(|report| stamped(report, second_at));
    assert_ne!(
        reported,
        first
            .progress
            .as_ref()
            .map(|report| stamped(report, first_at)),
        "the two reports differ in their time alone"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        reported,
        "the second report replaces the first and carries the later time"
    );
    Ok(())
}

pub async fn f262_a_progress_entry_sent_again_keeps_the_time_of_its_first_recording<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let interval = Duration::from_millis(PROGRESS_INTERVAL_MS);
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(backend, &create(), None, Some(PROGRESS_INTERVAL_MS)).await?,
    )
    .await?;
    let attempt = running.attempt();
    let node = running.responder.node_id;
    let entry = report_numbered(claimed_on(&attempt, node), 40, 7);
    let report_of = |entry: &crate::types::AttemptProgress, at| -> Option<Progress> {
        entry.progress.as_ref().map(|sent| stamped(sent, at))
    };

    let first_at = fixture.clock().advance(Duration::from_secs(2))?;
    backend.progress(std::slice::from_ref(&entry)).await?;
    let resent_at = fixture.clock().advance(Duration::from_secs(3))?;
    assert_eq!(
        backend.progress(std::slice::from_ref(&entry)).await?,
        vec![AttemptState::Running],
        "the entry sent again is answered as it was"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        report_of(&entry, first_at),
        "the time stays the first recording's"
    );
    assert_eq!(
        attempt_records(backend, running.call_id())
            .await?
            .into_iter()
            .map(|(_session, _node, lease_end)| lease_end)
            .collect::<Vec<_>>(),
        vec![later(resent_at, ATTEMPT_LEASE_TTL)],
        "the heartbeat still renews the lease"
    );
    let due_at = later(first_at, interval);
    assert_eq!(
        entries_due_for(&fixture, running.call_id(), due_at).await?,
        vec![(
            ExpiryKind::Progress,
            ExpirySubject::Attempt(attempt.clone())
        )],
        "the Progress entry still runs from the first recording: the resend re-armed nothing"
    );

    let other = report_numbered(claimed_on(&attempt, node), 50, 8);
    fixture.clock().advance(Duration::from_secs(1))?;
    backend.progress(std::slice::from_ref(&other)).await?;
    let again_at = fixture.clock().advance(Duration::from_secs(1))?;
    backend.progress(std::slice::from_ref(&entry)).await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        report_of(&entry, again_at),
        "an entry whose report another report replaced since is a new report: it is compared with the latest alone"
    );
    Ok(())
}

pub async fn f263_an_entry_delivered_twice_announces_and_stamps_once_and_a_report_of_an_ended_attempt_changes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let attempt = running.attempt();
    let node = running.responder.node_id;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    let entry = report_numbered(claimed_on(&attempt, node), 40, 1);

    let reported_at = fixture.clock().advance(Duration::from_secs(4))?;
    fixture.faults().duplicate(1);
    backend.progress(std::slice::from_ref(&entry)).await?;
    assert_eq!(
        super::events::next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Running,
        },
        "the report is announced"
    );
    super::event_stream::assert_silent(
        backend,
        Channel::Call(running.call_id()),
        &mut call_events,
        "and once, though the entry was delivered twice",
    )
    .await?;
    let recorded = entry
        .progress
        .as_ref()
        .map(|sent| stamped(sent, reported_at));
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        recorded,
        "the entry delivered twice is one report"
    );

    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    fixture.clock().advance(Duration::from_secs(1))?;
    assert_eq!(
        backend
            .progress(&[
                report_numbered(claimed_on(&attempt, node), 90, 2),
                heartbeat(&attempt, "stranger-session", node),
            ])
            .await?,
        vec![AttemptState::Gone, AttemptState::Gone],
        "the attempt has ended"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        recorded,
        "a report of an ended attempt changes neither the report nor its time"
    );
    Ok(())
}

pub async fn f279_a_report_id_of_one_attempt_is_a_new_report_on_the_next_attempt_of_the_branch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let node = running.responder.node_id;
    let first = report_numbered(claimed_on(&running.attempt(), node), 40, 7);

    let first_at = fixture.clock().advance(Duration::from_secs(2))?;
    backend.progress(std::slice::from_ref(&first)).await?;
    backend
        .complete(
            &running.attempt(),
            app_error(true),
            Next::Redeliver {
                queue_expires_at: running.call.deadline(),
                span_id: span_id("the second attempt"),
            },
        )
        .await?;
    let claimed = backend
        .claim_invocations(claim_request(&running.responder, "claim-of-the-second", 1))
        .await?;
    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(running.call_id(), 2)],
        "the redelivery is claimed as the second attempt"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        first
            .progress
            .as_ref()
            .map(|report| stamped(report, first_at)),
        "the second attempt has reported nothing yet"
    );

    let second_at = fixture.clock().advance(Duration::from_secs(3))?;
    let second = report_numbered(
        claimed_on(&unicast_attempt(running.call_id(), 2), node),
        40,
        7,
    );
    assert_eq!(
        backend.progress(std::slice::from_ref(&second)).await?,
        vec![AttemptState::Running]
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        second
            .progress
            .as_ref()
            .map(|report| stamped(report, second_at)),
        "the same id on the next attempt of the branch is a new report, recorded with the later time"
    );
    Ok(())
}
