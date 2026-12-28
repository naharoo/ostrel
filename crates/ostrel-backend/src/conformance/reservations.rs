//! The reservations a Backend of several shards takes on the shard that enforces a quota, before the shard of
//! the call admits it: sent again they attach, and one that nobody confirms lapses and frees the quota.

use ostrel_gateway_proto::identifiers::{CallId, Slot};

use super::dedup::concurrently;
use super::quotas::{admit_under, slots, throttled};
use super::samples::{new_call, op, remade_in};
use super::shards::first_slot_of;
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::types::{Admission, Made, NewCall, QuotaCheck};
use crate::{Backend, RESERVATION_LEASE};

fn orders() -> ostrel_gateway_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Place")
}

fn one_at_a_time() -> Vec<QuotaCheck> {
    vec![the_quota()]
}

fn the_quota() -> QuotaCheck {
    slots("per-client", "client-a", 1)
}

fn factory_error(source: crate::BoxError) -> ConformanceError {
    ConformanceError::Factory { source }
}

pub async fn f498_a_reservation_a_node_left_behind_is_taken_by_the_admission_it_was_made_for_and_a_resent_admission_takes_no_second_slot<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    if factory.shard_count() < 2 {
        return Ok(());
    }
    let shards = factory.shard_count();
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let started = backend.now().await?;
    let mut call = remade_in(
        new_call(&orders(), started),
        first_slot_of(shards, shards - 1)?,
    );
    call.quotas = one_at_a_time();

    factory
        .strand_reservation(backend.inner(), &call.call_id, &the_quota())
        .await
        .map_err(factory_error)?;
    let (_, rival) = admit_under(backend, one_at_a_time()).await?;
    assert_eq!(
        rival,
        throttled("per-client", std::time::Duration::ZERO),
        "the reservation another call holds counts against the limit"
    );

    let answer = backend.admit(call.clone()).await?;
    assert_eq!(
        answer,
        super::dedup::admitted(&call),
        "the admission the reservation was made for attaches to it and is admitted, and is not throttled by it"
    );
    for _ in 0..3 {
        let again = backend.admit(call.clone()).await?;
        assert_eq!(
            again,
            super::dedup::replayed(super::dedup::admitted(&call)),
            "an admission sent again is a replay and takes no second slot"
        );
    }
    let (_, third) = admit_under(backend, one_at_a_time()).await?;
    assert_eq!(
        third,
        throttled("per-client", std::time::Duration::ZERO),
        "the one slot is held by the one call"
    );
    Ok(())
}

pub async fn f499_a_reservation_nobody_confirms_holds_its_quota_until_its_lease_lapses_and_is_counted_when_taken_back<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const RACERS: usize = 8;

    if factory.shard_count() < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let ghost = CallId::generate_in(Slot::HOME);
    factory
        .strand_reservation(backend.inner(), &ghost, &the_quota())
        .await
        .map_err(factory_error)?;

    let started = backend.now().await?;
    let shards = factory.shard_count();
    let mut racers: Vec<NewCall> = Vec::with_capacity(RACERS);
    for racer in 0..RACERS {
        let on = u16::try_from(racer).map_err(|_unused| ConformanceError::Setup {
            what: "a racer of a shard",
        })? % shards;
        let mut call = remade_in(new_call(&orders(), started), first_slot_of(shards, on)?);
        call.quotas = one_at_a_time();
        racers.push(call);
    }
    let during = concurrently(
        racers
            .iter()
            .map(|call| backend.admit(call.clone()))
            .collect(),
    )
    .await;
    for answer in during {
        assert_eq!(
            answer?,
            throttled("per-client", std::time::Duration::ZERO),
            "while the reservation holds, no racing admission passes the limit"
        );
    }
    assert_eq!(
        factory
            .reclaimed_reservations(backend.inner())
            .await
            .map_err(factory_error)?,
        0,
        "nothing was taken back while the lease held"
    );

    fixture.clock().advance(RESERVATION_LEASE)?;
    let after = concurrently(
        racers
            .iter()
            .map(|call| backend.admit(call.clone()))
            .collect(),
    )
    .await;
    let mut admitted = Vec::new();
    let mut refused = 0_usize;
    for answer in after {
        match answer? {
            Admission::Admitted {
                call_id,
                made: Made::New,
                ..
            } => admitted.push(call_id),
            Admission::Throttled { quota, .. } if quota == "per-client" => refused += 1,
            Admission::Throttled { .. }
            | Admission::Attached { .. }
            | Admission::Conflict { .. }
            | Admission::Admitted { .. } => {
                return Err(ConformanceError::Setup {
                    what: "an admission of the racing calls answered neither admitted new nor throttled by the quota",
                });
            }
        }
    }
    assert_eq!(
        (admitted.len(), refused),
        (1, RACERS - 1),
        "once the lease has lapsed the quota is free for exactly one of the racing admissions"
    );
    assert_eq!(
        factory
            .reclaimed_reservations(backend.inner())
            .await
            .map_err(factory_error)?,
        1,
        "the lapsed reservation was taken back once and counted once"
    );

    assert!(
        racers.iter().any(|call| admitted.contains(&call.call_id)),
        "the admitted call is one of the racers"
    );
    let (_, next) = admit_under(backend, one_at_a_time()).await?;
    assert_eq!(
        next,
        throttled("per-client", std::time::Duration::ZERO),
        "the call that took the slot holds it"
    );
    Ok(())
}
