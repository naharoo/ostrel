//! What a Backend of several shards owes beyond what one does: a shard that is down takes only its own slots with
//! it, no shard's decision waits on another's clock, and a call that names its key is made where its key is.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, Slot};
use ostrel_values::NodeId;

use super::FaultyBackend;
use super::dedup::{KEY, SCOPE, idempotent};
use super::samples::{
    CALL_TIMEOUT, SampleDeadline, claim_request, dispatch_to, group, new_call, op, registration,
    remade_in, session,
};
use super::scenarios::{CLAIM_TTL, GROUP, ok_result};
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::types::{Admission, ClaimId, ExpiryKind, Made, Next};
use crate::{Backend, BackendError, ShardCount, ShardIndex, SlotMap};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const TEN_MINUTES_MICROS: i64 = 10 * 60 * 1_000_000;

fn setup(what: &'static str) -> ConformanceError {
    ConformanceError::Setup { what }
}

/// The first slot of `shard` of a Backend of `shards` shards.
pub(super) fn first_slot_of(shards: u16, shard: u16) -> Result<Slot, ConformanceError> {
    let map = SlotMap::new(ShardCount::new(shards).map_err(|_unused| setup("a count of shards"))?);
    let slots = map
        .slots_of(ShardIndex::new(shard))
        .ok_or_else(|| setup("a shard of the map"))?;
    Slot::new(slots.start).map_err(|_unused| setup("a slot of the map"))
}

/// A registration of `ops` whose credits are not kept on `shard`, so that a claim for it does not need that shard.
fn registration_off(
    shards: u16,
    shard: u16,
    ops: &[ostrel_gateway_proto::identifiers::OpId],
) -> Result<crate::types::Registration, ConformanceError> {
    registration_kept(shards, ops, |kept_on| kept_on != ShardIndex::new(shard))
}

/// A registration of `ops` whose credits are kept on `shard`, so that every claim for it needs that shard.
fn registration_on(
    shards: u16,
    shard: u16,
    ops: &[ostrel_gateway_proto::identifiers::OpId],
) -> Result<crate::types::Registration, ConformanceError> {
    registration_kept(shards, ops, |kept_on| kept_on == ShardIndex::new(shard))
}

fn registration_kept(
    shards: u16,
    ops: &[ostrel_gateway_proto::identifiers::OpId],
    wanted: impl Fn(ShardIndex) -> bool,
) -> Result<crate::types::Registration, ConformanceError> {
    let map = SlotMap::new(ShardCount::new(shards).map_err(|_unused| setup("a count of shards"))?);
    for _ in 0..256 {
        let candidate = registration(
            &session("responder-session"),
            NodeId::generate(),
            &group(GROUP),
            ops,
        );
        let kept_on = map.shard_of(crate::sharded::slot_of_key(&candidate.reg_id.to_string()));
        if wanted(kept_on) {
            return Ok(candidate);
        }
    }
    Err(setup(
        "a registration whose credits are kept where the test needs them",
    ))
}

/// A claim id, of the form `stem-N`, whose claim is anchored on a shard other than `down`: a claim whose anchor
/// shard is down is refused whatever else is true of it.
fn claim_anchored_off(shards: u16, down: u16, stem: &str) -> Result<String, ConformanceError> {
    let count = ShardCount::new(shards).map_err(|_unused| setup("a count of shards"))?;
    (0..256)
        .map(|number| format!("{stem}-{number}"))
        .find(|candidate| {
            ClaimId::try_from(candidate.as_str()).is_ok_and(|claim_id| {
                crate::sharded::start_shard(&claim_id, count) != ShardIndex::new(down)
            })
        })
        .ok_or_else(|| setup("a claim id anchored on a shard that is up"))
}

fn deadline_of(admission: &Admission) -> Result<ostrel_values::Ts, ConformanceError> {
    match admission {
        Admission::Admitted { deadline, .. } => Ok(*deadline),
        Admission::Attached { .. } | Admission::Conflict { .. } | Admission::Throttled { .. } => {
            Err(setup("the call is admitted"))
        }
    }
}

pub async fn f495_a_shard_that_is_down_fails_the_operations_of_its_slots_as_not_executed_while_a_call_of_another_slot_runs_to_its_end<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let down = shards - 1;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = op("acme.orders.v1.Orders/Create");
    let started = backend.now().await?;

    let stranded = remade_in(new_call(&orders, started), first_slot_of(shards, down)?);
    let living = remade_in(new_call(&orders, started), first_slot_of(shards, 0)?);
    let responder = registration_off(shards, down, std::slice::from_ref(&orders))?;
    backend.register(responder.clone()).await?;
    backend.admit(stranded.clone()).await?;
    let living_deadline = deadline_of(&backend.admit(living.clone()).await?)?;

    factory
        .fail_shard(backend.inner(), down)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    let read = backend.call(&stranded.call_id).await;
    assert!(
        matches!(read, Err(BackendError::NotExecuted { .. })),
        "a read of a call of the shard that is down fails as not executed: {read:?}"
    );
    let another = remade_in(new_call(&orders, started), first_slot_of(shards, down)?);
    let admitted = backend.admit(another.clone()).await;
    assert!(
        matches!(&admitted, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "an admission into the shard that is down fails as not executed and retryable: {admitted:?}"
    );

    let own = backend
        .dispatch(&living.call_id, dispatch_to(&group(GROUP), living_deadline))
        .await?;
    assert!(
        matches!(own, crate::types::Transition::Applied(_)),
        "the call of a shard that is up is dispatched while another shard is down"
    );
    let claim_id = claim_anchored_off(shards, down, "claim-while-down")?;
    let mut claimed = backend
        .claim_invocations(claim_request(&responder, &claim_id, 1))
        .await?;
    let invocation = claimed
        .invocations
        .pop()
        .ok_or_else(|| setup("the responder claims the call of the shard that is up"))?;
    assert_eq!(
        invocation.attempt_ref.call_id, living.call_id,
        "the claim hands out the call of the shard that is up"
    );
    backend
        .complete(&invocation.attempt_ref, ok_result("done"), Next::Final)
        .await?;
    assert!(
        backend.result(&living.call_id).await?.is_some(),
        "the call of the shard that is up ended with its result while the other shard was down"
    );

    factory
        .restore_shard(backend.inner(), down)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;
    assert!(
        backend.call(&stranded.call_id).await?.is_some(),
        "the call the shard held before it went down is there when it answers again"
    );
    assert_eq!(
        backend.admit(another.clone()).await?,
        Admission::Admitted {
            call_id: another.call_id,
            made: Made::New,
            admitted_at: backend.now().await?,
            deadline: crate::clock::instant_after(backend.now().await?, CALL_TIMEOUT)
                .ok_or_else(|| setup("a deadline"))?,
        },
        "the admission that failed is made when it is sent again"
    );
    Ok(())
}

pub async fn f500_a_claim_for_a_registration_whose_credits_are_kept_on_a_shard_that_is_down_is_refused_as_not_executed_and_starts_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let down = shards - 1;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = op("acme.orders.v1.Orders/Create");
    let started = backend.now().await?;

    let living = remade_in(new_call(&orders, started), first_slot_of(shards, 0)?);
    let responder = registration_on(shards, down, std::slice::from_ref(&orders))?;
    backend.register(responder.clone()).await?;
    let deadline = deadline_of(&backend.admit(living.clone()).await?)?;
    backend
        .dispatch(&living.call_id, dispatch_to(&group(GROUP), deadline))
        .await?;

    factory
        .fail_shard(backend.inner(), down)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;
    let claim_id = claim_anchored_off(shards, down, "claim-credits-down")?;
    let refused = backend
        .claim_invocations(claim_request(&responder, &claim_id, 1))
        .await;
    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "a claim whose credits are kept on a shard that is down is refused as not executed and retryable: {refused:?}"
    );

    factory
        .restore_shard(backend.inner(), down)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-credits-up", 1))
        .await?;
    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![living.call_id],
        "the refused claim started nothing: the call is claimed when the shard answers again"
    );
    Ok(())
}

pub async fn f501_calls_of_different_slots_are_claimed_by_one_registration_and_each_ends_with_its_own_result<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = op("acme.orders.v1.Orders/Create");
    let started = backend.now().await?;
    let responder = registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&orders),
    );
    backend.register(responder.clone()).await?;

    let mut calls = Vec::new();
    for shard in [0, shards - 1] {
        let call = remade_in(new_call(&orders, started), first_slot_of(shards, shard)?);
        let deadline = deadline_of(&backend.admit(call.clone()).await?)?;
        backend
            .dispatch(&call.call_id, dispatch_to(&group(GROUP), deadline))
            .await?;
        calls.push(call.call_id);
    }

    let mut invocations = Vec::new();
    for claim in ["claim-two-slots-a", "claim-two-slots-b"] {
        invocations.extend(
            backend
                .claim_invocations(claim_request(&responder, claim, 2))
                .await?
                .invocations,
        );
    }
    let mut claimed_calls: Vec<CallId> = invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.call_id)
        .collect();
    claimed_calls.sort();
    calls.sort();
    assert_eq!(
        claimed_calls, calls,
        "the claims hand out the calls of both slots, one each"
    );
    for invocation in &invocations {
        backend
            .complete(&invocation.attempt_ref, ok_result("done"), Next::Final)
            .await?;
    }
    for call in &calls {
        assert!(
            backend.result(call).await?.is_some(),
            "the call {call} ended with its own result"
        );
    }
    Ok(())
}

pub async fn f496_a_call_expires_by_the_clock_of_its_own_shard_whatever_the_clock_of_the_home_shard_reads<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let orders = op("acme.orders.v1.Orders/Create");
    for ahead in [true, false] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let offset = if ahead {
            TEN_MINUTES_MICROS
        } else {
            -TEN_MINUTES_MICROS
        };
        factory
            .skew_shard_clock(backend.inner(), shards - 1, offset)
            .await
            .map_err(|source| ConformanceError::Factory { source })?;
        let home_reads = backend.now().await?;
        let call = new_call(&orders, home_reads);
        let admission = backend.admit(call.clone()).await?;
        let deadline = deadline_of(&admission)?;
        let Admission::Admitted { admitted_at, .. } = admission else {
            return Err(setup("the call is admitted"));
        };
        assert_eq!(
            admitted_at.unix_micros(),
            home_reads.unix_micros() + offset,
            "ahead={ahead}: the admission is stamped from the clock of the shard of the call"
        );
        assert_eq!(
            deadline.unix_micros(),
            admitted_at.unix_micros()
                + i64::try_from(CALL_TIMEOUT.as_micros()).map_err(|_unused| setup("a timeout"))?,
            "ahead={ahead}: the deadline is the admission plus the timeout, on the same clock"
        );

        let to_one_before = Duration::from_micros(
            u64::try_from(deadline.unix_micros() - offset - home_reads.unix_micros())
                .map_err(|_unused| setup("a time before the deadline"))?,
        )
        .saturating_sub(ONE_MICROSECOND);
        fixture.clock().advance(to_one_before)?;
        let early = backend
            .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 10, CLAIM_TTL)
            .await?;
        assert!(
            early.is_empty(),
            "ahead={ahead}: the deadline has not come on the clock of the shard of the call, whatever the home shard reads"
        );
        fixture.clock().advance(ONE_MICROSECOND)?;
        let due = backend
            .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 10, CLAIM_TTL)
            .await?;
        assert_eq!(
            due.len(),
            1,
            "ahead={ahead}: the deadline of the call has come on the clock of its own shard"
        );
    }
    Ok(())
}

pub async fn f497_a_call_whose_id_is_not_made_in_the_slot_of_its_key_is_refused_as_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let started = backend.now().await?;

    let original = idempotent(started, "request-a");
    let key_shard = {
        let map =
            SlotMap::new(ShardCount::new(shards).map_err(|_unused| setup("a count of shards"))?);
        map.shard_of(original.call_id.slot()).get()
    };
    let elsewhere = first_slot_of(shards, (key_shard + 1) % shards)?;
    let mut misplaced = idempotent(started, "request-a");
    misplaced.call_id = CallId::generate_in(elsewhere);
    misplaced.record.call_id = misplaced.call_id.to_string();
    let refused = backend.admit(misplaced.clone()).await;
    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "a keyed call made in a slot that is not its key's is refused as invalid: {refused:?}"
    );
    assert_eq!(
        backend.call(&misplaced.call_id).await?,
        None,
        "the refused call is stored nowhere"
    );
    assert_eq!(
        backend
            .dedup_record(&original.op, SCOPE, KEY)
            .await?
            .map(|record| record.call_id),
        None,
        "and the refused call claimed no dedup record"
    );

    assert_eq!(
        backend.admit(original.clone()).await?,
        super::dedup::admitted(&original),
        "a call made in the slot of its key is admitted"
    );
    let duplicate = idempotent(started, "request-a");
    assert_eq!(
        backend.admit(duplicate).await?,
        super::dedup::attached(&original, crate::types::DedupRecordState::InFlight),
        "a duplicate made in the slot of the key finds the record of the original and attaches to it"
    );
    Ok(())
}

/// A claim id, of the form `stem-N`, whose claim starts on `shard`, the first shard it visits.
fn claim_starting_on(shards: u16, shard: u16, stem: &str) -> Result<String, ConformanceError> {
    let count = ShardCount::new(shards).map_err(|_unused| setup("a count of shards"))?;
    (0..256)
        .map(|number| format!("{stem}-{number}"))
        .find(|candidate| {
            ClaimId::try_from(candidate.as_str()).is_ok_and(|claim_id| {
                crate::sharded::start_shard(&claim_id, count) == ShardIndex::new(shard)
            })
        })
        .ok_or_else(|| setup("a claim id that starts on the shard the test needs"))
}

/// The longest the test waits for the first send to reach its gate before it fails.
const HELD_BOUND: Duration = Duration::from_secs(60);

pub async fn f502_a_claim_sent_again_through_another_router_or_after_a_restart_is_answered_by_the_shard_that_holds_its_entries<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = op("acme.orders.v1.Orders/Create");
    let started = backend.now().await?;
    let responder = registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&orders),
    );
    backend.register(responder.clone()).await?;
    let call = remade_in(
        new_call(&orders, started),
        first_slot_of(shards, shards - 1)?,
    );
    let deadline = deadline_of(&backend.admit(call.clone()).await?)?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), deadline))
        .await?;
    let claim = claim_starting_on(shards, 0, "claim-across-routers")?;

    let first = backend
        .claim_invocations(claim_request(&responder, &claim, 1))
        .await?;
    assert_eq!(first.invocations.len(), 1, "the claim takes the call");

    let other = FaultyBackend::new(
        factory
            .another_router(backend.inner())
            .await
            .map_err(|source| ConformanceError::Factory { source })?,
    );
    let through_another = other
        .claim_invocations(claim_request(&responder, &claim, 1))
        .await?;
    assert_eq!(
        through_another, first,
        "a claim sent again through another router is answered what the first send took"
    );
    let another_claim = other
        .claim_invocations(claim_request(&responder, "claim-of-another-id", 1))
        .await?;
    assert!(
        another_claim.invocations.is_empty(),
        "the call is not given twice: {another_claim:?}"
    );
    drop(other);

    let restarted = FaultyBackend::new(
        factory
            .another_router(backend.inner())
            .await
            .map_err(|source| ConformanceError::Factory { source })?,
    );
    let after_restart = restarted
        .claim_invocations(claim_request(&responder, &claim, 1))
        .await?;
    assert_eq!(
        after_restart, first,
        "a claim sent again by a router that remembers nothing is answered what the first send took"
    );
    Ok(())
}

pub async fn f503_a_claim_sent_through_two_routers_at_once_is_started_by_one_and_the_other_is_refused_as_not_executed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let place = super::group_concurrency::place();
    let responder = registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&place),
    );
    backend.register(responder.clone()).await?;
    let started = backend.now().await?;
    let limited_on = |shard: u16| -> Result<_, ConformanceError> {
        Ok(remade_in(
            super::group_concurrency::limited(&place, started, 2),
            first_slot_of(shards, shard)?,
        ))
    };
    let on_second = limited_on(1)?;
    backend.admit(on_second.clone()).await?;
    backend
        .dispatch(
            &on_second.call_id,
            dispatch_to(&group(GROUP), on_second.deadline()),
        )
        .await?;
    let claim = claim_starting_on(shards, 0, "claim-through-two-routers")?;
    let other = FaultyBackend::new(
        factory
            .another_router(backend.inner())
            .await
            .map_err(|source| ConformanceError::Factory { source })?,
    );
    let on_its_way = factory
        .hold_limited_steps_of(backend.inner(), 1)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    let request = claim_request(&responder, &claim, 5);
    let first_send = backend.claim_invocations(request.clone());
    let meanwhile = async {
        tokio::time::timeout(HELD_BOUND, on_its_way.until_calls(1))
            .await
            .map_err(|_elapsed| setup("the first send reaches the step of the second shard"))?;
        factory
            .hold_limited_steps_of(backend.inner(), 1)
            .await
            .map_err(|source| ConformanceError::Factory { source })?
            .release();
        let on_first = limited_on(0)?;
        backend.admit(on_first.clone()).await?;
        backend
            .dispatch(
                &on_first.call_id,
                dispatch_to(&group(GROUP), on_first.deadline()),
            )
            .await?;
        let rival = other.claim_invocations(request.clone()).await;
        on_its_way.release();
        Ok::<_, ConformanceError>((on_first, rival))
    };
    let (first, meanwhile) = tokio::join!(first_send, meanwhile);
    let (on_first, rival) = meanwhile?;
    let first = first?;

    assert!(
        matches!(&rival, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "the send of the same claim id through another router, while the first is on its way, is refused as not executed and retryable: {rival:?}"
    );
    assert_eq!(
        first
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![on_second.call_id],
        "the first send takes the call of the shard it was on"
    );
    let resent = other.claim_invocations(request).await?;
    assert_eq!(
        resent, first,
        "once the first send has ended, the claim sent again is answered what it took"
    );
    let later = backend
        .claim_invocations(claim_request(&responder, "claim-of-a-later-id", 5))
        .await?;
    assert_eq!(
        later
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![on_first.call_id],
        "the call of the first shard was left queued by the refused send"
    );
    Ok(())
}

async fn a_pushed_orders_contract<B: Backend>(
    backend: &B,
) -> Result<
    (
        ostrel_gateway_proto::identifiers::ContractPackage,
        std::collections::BTreeSet<ostrel_gateway_proto::identifiers::OpId>,
    ),
    ConformanceError,
> {
    let orders = super::samples::package("acme.orders.v1");
    backend
        .put_revision(
            super::samples::revision_write(&orders, "orders-1"),
            super::samples::seq(0),
        )
        .await?;
    let ops = std::collections::BTreeSet::from([op("acme.orders.v1.Orders/Create")]);
    Ok((orders, ops))
}

pub async fn f504_a_call_admitted_on_another_shard_while_a_contract_deletion_waits_to_write_is_refused_and_the_deletion_leaves_no_call_of_the_contract<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (orders, ops) = a_pushed_orders_contract(backend).await?;
    let started = backend.now().await?;
    let at_the_write = factory
        .hold_contract_deletions_of(backend.inner(), 0)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    let deleting = backend.delete_contract(&orders, super::samples::seq(1), &ops);
    let meanwhile = async {
        tokio::time::timeout(HELD_BOUND, at_the_write.until_calls(1))
            .await
            .map_err(|_elapsed| setup("the deletion reaches its write"))?;
        let late = backend
            .admit(remade_in(
                new_call(&op("acme.orders.v1.Orders/Create"), started),
                first_slot_of(shards, 1)?,
            ))
            .await;
        at_the_write.release();
        Ok::<_, ConformanceError>(late)
    };
    let (deleted, late) = tokio::join!(deleting, meanwhile);
    let late = late?;

    assert!(
        matches!(&late, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "a call of an op of the contract, admitted once its deletion has looked for calls and not yet written, is refused as not executed and retryable: {late:?}"
    );
    assert!(
        matches!(
            deleted?,
            crate::types::ContractDeletion::Decided(crate::types::PutRevision::Written { .. })
        ),
        "the deletion that saw no call is written"
    );
    assert_eq!(
        calls_of(backend, &op("acme.orders.v1.Orders/Create")).await?,
        0,
        "no call of the deleted contract is left"
    );
    Ok(())
}

async fn calls_of<B: Backend>(
    backend: &B,
    op: &ostrel_gateway_proto::identifiers::OpId,
) -> Result<usize, ConformanceError> {
    let listed = backend
        .calls(
            crate::types::CallFilter {
                op: Some(op.clone()),
                ..crate::types::CallFilter::default()
            },
            crate::types::Page {
                after: None,
                limit: std::num::NonZeroU32::new(100).ok_or_else(|| setup("a page"))?,
            },
        )
        .await?;
    Ok(listed.items.len())
}

pub async fn f505_a_contract_deletion_refused_as_in_use_leaves_every_op_of_it_open_to_admission_on_every_shard<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (orders, ops) = a_pushed_orders_contract(backend).await?;
    let started = backend.now().await?;
    let create = op("acme.orders.v1.Orders/Create");
    backend
        .admit(remade_in(
            new_call(&create, started),
            first_slot_of(shards, 1)?,
        ))
        .await?;

    let refused = backend
        .delete_contract(&orders, super::samples::seq(1), &ops)
        .await?;
    assert_eq!(
        refused,
        crate::types::ContractDeletion::InUse { ops: ops.clone() },
        "a call that is not terminal keeps its op in use"
    );
    for shard in 0..shards {
        let admitted = backend
            .admit(remade_in(
                new_call(&create, started),
                first_slot_of(shards, shard)?,
            ))
            .await?;
        assert!(
            matches!(admitted, Admission::Admitted { .. }),
            "the op is open to admission on shard {shard} once the deletion was refused: {admitted:?}"
        );
    }
    Ok(())
}

pub async fn f506_a_contract_deletion_while_a_shard_cannot_be_asked_is_refused_as_not_executed_and_leaves_the_contract_and_every_op_open<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let down = shards - 1;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (orders, ops) = a_pushed_orders_contract(backend).await?;
    let started = backend.now().await?;
    let create = op("acme.orders.v1.Orders/Create");

    factory
        .fail_shard(backend.inner(), down)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;
    let refused = backend
        .delete_contract(&orders, super::samples::seq(1), &ops)
        .await;
    factory
        .restore_shard(backend.inner(), down)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "a deletion while a shard cannot be asked is refused as not executed and retryable: {refused:?}"
    );
    for shard in 0..shards {
        let admitted = backend
            .admit(remade_in(
                new_call(&create, started),
                first_slot_of(shards, shard)?,
            ))
            .await?;
        assert!(
            matches!(admitted, Admission::Admitted { .. }),
            "the op is open to admission on shard {shard} after the refusal: {admitted:?}"
        );
    }
    Ok(())
}

pub async fn f507_a_call_sent_again_while_its_op_is_closed_by_a_deletion_is_answered_as_before<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (orders, ops) = a_pushed_orders_contract(backend).await?;
    let started = backend.now().await?;
    let holder = idempotent(started, "request-one");
    let attaching = idempotent(started, "request-one");
    backend.admit(holder.clone()).await?;
    let attached = backend.admit(attaching.clone()).await?;
    backend
        .cancel(
            crate::types::CallSelector::CallId(holder.call_id),
            crate::types::CancelRequest {
                reason: "the holder gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await?;
    let at_the_write = factory
        .hold_contract_deletions_of(backend.inner(), 0)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    let deleting = backend.delete_contract(&orders, super::samples::seq(1), &ops);
    let meanwhile = async {
        tokio::time::timeout(HELD_BOUND, at_the_write.until_calls(1))
            .await
            .map_err(|_elapsed| setup("the deletion reaches its write"))?;
        let again = backend.admit(attaching.clone()).await;
        at_the_write.release();
        Ok::<_, ConformanceError>(again)
    };
    let (deleted, again) = tokio::join!(deleting, meanwhile);
    deleted?;

    let again = again??;
    assert!(
        matches!(
            (&again, &attached),
            (
                Admission::Attached { call_id, .. },
                Admission::Attached { call_id: first, .. }
            ) if call_id == first
        ),
        "a call sent again is answered what it was answered, whatever closes its op: {again:?} after {attached:?}"
    );
    Ok(())
}

pub async fn f508_a_closure_that_lapses_before_the_deletion_writes_leaves_no_call_of_a_deleted_contract_and_no_op_closed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let shards = factory.shard_count();
    if shards < 2 {
        return Ok(());
    }
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (orders, ops) = a_pushed_orders_contract(backend).await?;
    let create = op("acme.orders.v1.Orders/Create");
    let at_the_write = factory
        .hold_contract_deletions_of(backend.inner(), 0)
        .await
        .map_err(|source| ConformanceError::Factory { source })?;

    let deleting = backend.delete_contract(&orders, super::samples::seq(1), &ops);
    let meanwhile = async {
        tokio::time::timeout(HELD_BOUND, at_the_write.until_calls(1))
            .await
            .map_err(|_elapsed| setup("the deletion reaches its write"))?;
        fixture
            .clock()
            .advance(Duration::from_hours(1))
            .map_err(|_unused| setup("a clock that moves"))?;
        let late = backend
            .admit(remade_in(
                new_call(&create, backend.now().await?),
                first_slot_of(shards, shards - 1)?,
            ))
            .await;
        at_the_write.release();
        Ok::<_, ConformanceError>(late)
    };
    let (deleted, late) = tokio::join!(deleting, meanwhile);
    let late = late?;

    assert!(
        matches!(
            late,
            Ok(Admission::Admitted {
                made: crate::types::Made::New,
                ..
            })
        ),
        "a call of a contract that stands is admitted once the closure that lapsed is settled with the home shard: {late:?}"
    );
    assert!(
        matches!(&deleted, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "the deletion that lost its closure is refused as not executed and retryable: {deleted:?}"
    );
    let reopened = backend
        .admit(remade_in(
            new_call(&create, backend.now().await?),
            first_slot_of(shards, 1)?,
        ))
        .await;
    assert!(
        matches!(reopened, Ok(Admission::Admitted { .. })),
        "the contract stands, so its op is open to admission on every shard: {reopened:?}"
    );
    Ok(())
}
