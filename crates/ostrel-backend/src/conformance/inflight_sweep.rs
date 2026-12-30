//! The Dedup Records of calls that are gone: an `IN_FLIGHT` record names the call that owns it, and when that
//! call's record is lost the record reads as absent and `sweep(Dedup)` deletes it.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::CallId;

use super::dedup::{
    SCOPE, SWEEP_MARGIN_CEILING, TERMS, WINDOW, admitted, create, idempotent, in_flight, keyed_with,
};
use super::samples::later;
use super::scenarios::{ok_result, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::Next;
use crate::types::{NewCall, SweepKind};

const ONE_SECOND: Duration = Duration::from_secs(1);

/// The key of the n-th record of a scenario.
fn key_of(n: u32) -> String {
    format!("order-{n}")
}

/// Admits a call of `create` under the key of the n-th record at the current Backend time, then moves the clock
/// a second, so that the records of a scenario are admitted in the order of their numbers.
async fn claim<B: Backend>(
    fixture: &ConformanceFixture<B>,
    n: u32,
) -> Result<NewCall, ConformanceError> {
    let backend = fixture.backend();
    let call = keyed_with(
        &create(),
        backend.now().await?,
        (SCOPE, &key_of(n)),
        "request",
        TERMS,
    );
    assert_eq!(
        backend.admit(call.clone()).await?,
        admitted(&call),
        "the call of record {n} owns a record of its own"
    );
    fixture.clock().advance(ONE_SECOND)?;
    Ok(call)
}

async fn owner_of<B: Backend>(
    backend: &B,
    n: u32,
) -> Result<Option<(CallId, bool)>, ConformanceError> {
    Ok(backend
        .dedup_record(&create(), SCOPE, &key_of(n))
        .await?
        .map(|record| (record.call_id, record.state == in_flight())))
}

pub async fn f408_a_sweep_deletes_the_in_flight_records_of_calls_that_are_gone_up_to_its_batch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    for n in 1..=3 {
        let call = claim(&fixture, n).await?;
        factory
            .lose_call(backend.inner(), &call.call_id)
            .await
            .map_err(|source| ConformanceError::Factory { source })?;
    }

    for n in 1..=3 {
        assert_eq!(
            owner_of(backend, n).await?,
            None,
            "the record of a call that is gone reads as absent before any sweep (record {n})"
        );
    }
    let swept = [
        backend.sweep(SweepKind::Dedup, 2).await?,
        backend.sweep(SweepKind::Dedup, 2).await?,
        backend.sweep(SweepKind::Dedup, 2).await?,
    ];
    assert_eq!(
        swept,
        [2, 1, 0],
        "a sweep deletes no more than its batch, and what a sweep left is deleted by the next"
    );
    Ok(())
}

pub async fn f409_a_sweep_keeps_the_in_flight_record_of_a_call_that_lives_however_many_come_before_a_gone_one<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = claim(&fixture, 1).await?;
    let second = claim(&fixture, 2).await?;
    let third = claim(&fixture, 3).await?;
    let gone = claim(&fixture, 4).await?;
    factory
        .lose_call(backend.inner(), &gone.call_id)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    let swept = [
        backend.sweep(SweepKind::Dedup, 2).await?,
        backend.sweep(SweepKind::Dedup, 2).await?,
    ];
    let and_after = backend.sweep(SweepKind::Dedup, 2).await?;

    assert_eq!(
        swept.iter().sum::<u64>(),
        1,
        "the two sweeps that look at all four records delete the one whose call is gone and no other"
    );
    assert_eq!(
        and_after, 0,
        "a record whose call lives is never deleted, and nothing else is left to delete"
    );
    for (n, call) in [(1, &first), (2, &second), (3, &third)] {
        assert_eq!(
            owner_of(backend, n).await?,
            Some((call.call_id, true)),
            "record {n} is still IN_FLIGHT for its call, which lives"
        );
    }
    assert_eq!(
        owner_of(backend, 4).await?,
        None,
        "the record of the call that is gone is gone"
    );
    Ok(())
}

pub async fn f410_a_sweep_keeps_the_in_flight_record_that_a_later_call_claimed_after_its_call_was_lost<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let lost = claim(&fixture, 1).await?;
    factory
        .lose_call(backend.inner(), &lost.call_id)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    let later = claim(&fixture, 1).await?;
    let swept = backend.sweep(SweepKind::Dedup, 10).await?;

    assert_eq!(
        swept, 0,
        "the key was claimed again by a call that lives: nothing is deleted"
    );
    assert_eq!(
        owner_of(backend, 1).await?,
        Some((later.call_id, true)),
        "the record is the later call's, IN_FLIGHT"
    );
    assert_eq!(
        backend.sweep(SweepKind::Dedup, 10).await?,
        0,
        "and it stays however often the sweep looks"
    );
    Ok(())
}

pub async fn f424_a_sweep_deletes_no_more_than_its_batch_of_expired_and_in_flight_records_together<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let original = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, original.clone()).await?;
    backend
        .admit(idempotent(conformance_start(), "request-a"))
        .await?;
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    for n in 1..=3 {
        let call = claim(&fixture, n).await?;
        factory
            .lose_call(backend.inner(), &call.call_id)
            .await
            .map_err(|source| ConformanceError::Factory { source })?;
    }
    fixture
        .clock()
        .set(later(conformance_start(), WINDOW + SWEEP_MARGIN_CEILING))?;

    let mut swept = Vec::new();
    loop {
        let deleted = backend.sweep(SweepKind::Dedup, 2).await?;
        if deleted == 0 {
            break;
        }
        swept.push(deleted);
        assert!(swept.len() <= 5, "the sweeps never end: {swept:?}");
    }

    assert!(
        swept.iter().all(|deleted| *deleted <= 2),
        "no sweep deletes more than its batch whatever kinds of record it reaches: {swept:?}"
    );
    assert_eq!(
        swept.iter().sum::<u64>(),
        5,
        "the expired record, the stored answer and the three records of calls that are gone are all deleted: {swept:?}"
    );
    Ok(())
}

pub async fn f426_a_record_a_sweep_looked_at_while_its_call_lived_is_deleted_by_a_later_sweep_once_the_call_is_lost<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = claim(&fixture, 1).await?;
    assert_eq!(
        backend.sweep(SweepKind::Dedup, 2).await?,
        0,
        "the call lives, so its record is looked at and kept"
    );
    factory
        .lose_call(backend.inner(), &call.call_id)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    assert_eq!(
        backend.sweep(SweepKind::Dedup, 2).await?,
        1,
        "a record that was looked at while its call lived is not forgotten: the call is lost and the next sweep deletes it"
    );
    Ok(())
}
