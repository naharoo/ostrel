use std::time::Duration;

use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::Ts;

use super::dedup::concurrently;
use super::samples::{
    DISPATCH_GRACE, dispatch_to, earlier, group, later, new_call, node, op, parse, subjects,
};
use super::scenarios::{CLAIM_TTL, GROUP};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{ClaimId, Expired, ExpiryId, ExpiryKind, ExpirySubject, NewCall};
use crate::{Backend, BackendError};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const KIND: ExpiryKind = ExpiryKind::Dispatch;
const NODE_TTL: Duration = Duration::from_secs(15);

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn claim_id(text: &str) -> ClaimId {
    parse(text)
}

fn first_due() -> Ts {
    later(conformance_start(), DISPATCH_GRACE)
}

/// The instant the entries of the calls admitted at `conformance_start` are claimed at.
fn claim_time() -> Ts {
    later(first_due(), ONE_MICROSECOND)
}

async fn admit_calls<B: Backend>(
    backend: &FaultyBackend<B>,
    count: usize,
) -> Result<Vec<NewCall>, ConformanceError> {
    let mut calls = Vec::new();
    for _ in 0..count {
        let call = new_call(&create(), conformance_start());
        backend.admit(call.clone()).await?;
        calls.push(call);
    }
    Ok(calls)
}

fn ids(claimed: &[Expired]) -> Vec<ExpiryId> {
    claimed.iter().map(|expired| expired.id().clone()).collect()
}

fn named(calls: &[NewCall]) -> Vec<String> {
    let mut named: Vec<String> = calls.iter().map(|call| call.call_id.to_string()).collect();
    named.sort_unstable();
    named
}

/// The calls the dispatch entries of `claimed` are about, in a fixed order.
fn claimed_calls(claimed: &[Expired]) -> Vec<String> {
    let mut named: Vec<String> = claimed
        .iter()
        .filter_map(|expired| match expired.subject() {
            ExpirySubject::Call(call_id) => Some(call_id.to_string()),
            ExpirySubject::Node(_) | ExpirySubject::Branch { .. } | ExpirySubject::Attempt(_) => {
                None
            }
        })
        .collect();
    named.sort_unstable();
    named
}

async fn unrepeated_claim<B: Backend>(
    backend: &FaultyBackend<B>,
    kind: ExpiryKind,
) -> Result<Vec<String>, ConformanceError> {
    Ok(claimed_calls(
        &backend
            .claim_expired(ClaimId::generate(), kind, 100, CLAIM_TTL)
            .await?,
    ))
}

async fn repeatable<B: Backend>(
    backend: &FaultyBackend<B>,
    id: &str,
    kind: ExpiryKind,
) -> Result<Vec<Expired>, ConformanceError> {
    Ok(backend
        .claim_expired(claim_id(id), kind, 100, CLAIM_TTL)
        .await?)
}

pub async fn f288_a_reaper_claim_whose_answer_was_lost_and_is_sent_again_returns_the_same_entries<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;

    fixture.faults().drop_claims(1);
    let lost = repeatable(backend, "reaper-a", KIND).await?;
    assert_eq!(
        claimed_calls(&lost),
        Vec::<String>::new(),
        "the answer of the first claim never reached the reaper"
    );
    let repeated = repeatable(backend, "reaper-a", KIND).await?;
    assert_eq!(
        claimed_calls(&repeated),
        named(&calls),
        "the claim sent again returns the entries the lost answer carried"
    );
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "another reaper still finds them hidden"
    );
    Ok(())
}

pub async fn f289_a_repeated_claim_returns_its_entries_and_leaves_the_hold_where_the_first_claim_put_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;
    fixture.faults().drop_claims(1);
    repeatable(backend, "reaper-a", KIND).await?;

    let repeated_at = later(claim_time(), Duration::from_secs(10));
    fixture.clock().set(repeated_at)?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-a", KIND).await?),
        named(&calls),
        "the repeat returns the entries"
    );

    fixture
        .clock()
        .set(later(claim_time(), Duration::from_secs(29)))?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "the entries are still hidden before the hold of the first claim ends"
    );
    fixture.clock().set(later(claim_time(), CLAIM_TTL))?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&calls),
        "the hold ended a claim ttl after the first claim: the repeat did not extend it"
    );
    Ok(())
}

pub async fn f307_a_claim_repeated_one_microsecond_before_its_hold_ends_leaves_the_entries_due_for_another_claim_at_that_instant<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;
    fixture.faults().drop_claims(1);
    repeatable(backend, "reaper-a", KIND).await?;

    let hold_ends = later(claim_time(), CLAIM_TTL);
    fixture.clock().set(earlier(hold_ends, ONE_MICROSECOND))?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-a", KIND).await?),
        named(&calls),
        "the repeat, one microsecond before the hold ends, returns the entries"
    );
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "they are still hidden from another claim at that instant"
    );
    fixture.clock().set(hold_ends)?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&calls),
        "one microsecond later the hold the first claim set has ended, whatever the repeat did"
    );
    Ok(())
}

pub async fn f290_a_claim_sent_again_after_its_hold_lapsed_claims_the_due_entries_afresh<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;
    fixture.faults().drop_claims(1);
    repeatable(backend, "reaper-a", KIND).await?;

    fixture.clock().set(later(claim_time(), CLAIM_TTL))?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-a", KIND).await?),
        named(&calls),
        "the entries are due again and the id claims them afresh"
    );
    Ok(())
}

pub async fn f291_a_claim_sent_again_does_not_return_entries_another_claim_took_after_its_hold_lapsed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;
    repeatable(backend, "reaper-a", KIND).await?;

    let taken_at = later(claim_time(), CLAIM_TTL);
    fixture.clock().set(taken_at)?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&calls),
        "another reaper takes what the lapsed hold released"
    );
    fixture
        .clock()
        .set(later(taken_at, Duration::from_secs(1)))?;
    assert_eq!(
        repeatable(backend, "reaper-a", KIND).await?,
        Vec::new(),
        "the first reaper's claim, sent again, no longer holds them"
    );
    fixture.clock().set(later(taken_at, CLAIM_TTL))?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&calls),
        "the repeat did not extend the other claim's hold: it ended a claim ttl after that claim"
    );
    Ok(())
}

pub async fn f292_a_claim_id_sent_again_with_another_batch_or_ttl_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;
    repeatable(backend, "reaper-a", KIND).await?;

    fixture
        .clock()
        .set(later(claim_time(), Duration::from_secs(10)))?;
    let other_batch = backend
        .claim_expired(claim_id("reaper-a"), KIND, 1, CLAIM_TTL)
        .await;
    assert!(
        matches!(other_batch, Err(BackendError::Invalid { .. })),
        "a repeat with another batch is a reused id, got {other_batch:?}"
    );
    let other_ttl = backend
        .claim_expired(
            claim_id("reaper-a"),
            KIND,
            100,
            later_by(CLAIM_TTL, Duration::from_secs(1)),
        )
        .await;
    assert!(
        matches!(other_ttl, Err(BackendError::Invalid { .. })),
        "a repeat with another claim ttl is a reused id, got {other_ttl:?}"
    );

    fixture.clock().set(later(claim_time(), CLAIM_TTL))?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&calls),
        "the refused repeats renewed nothing: the hold ended a claim ttl after the first claim"
    );
    Ok(())
}

fn later_by(base: Duration, by: Duration) -> Duration {
    base + by
}

pub async fn f293_a_released_claim_makes_its_entries_due_for_another_reaper_at_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;
    repeatable(backend, "reaper-a", KIND).await?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "the claim hides its entries before it is released"
    );

    backend.release_expired(KIND, &claim_id("reaper-a")).await?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-b", KIND).await?),
        named(&calls),
        "another reaper's claim takes them at once, while the hold of the released claim has not ended"
    );
    Ok(())
}

pub async fn f294_releasing_a_claim_that_is_unknown_released_or_replayed_changes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;

    repeatable(backend, "reaper-b", KIND).await?;
    backend
        .release_expired(KIND, &claim_id("reaper-unknown"))
        .await?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "releasing an unknown claim leaves the entries of another claim hidden"
    );

    backend.release_expired(KIND, &claim_id("reaper-b")).await?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-c", KIND).await?),
        named(&calls),
        "the release made the entries due and another claim took them"
    );
    backend.release_expired(KIND, &claim_id("reaper-b")).await?;
    fixture.faults().duplicate(1);
    backend.release_expired(KIND, &claim_id("reaper-b")).await?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "a release of a claim already released, sent twice, leaves the next claim's entries hidden"
    );

    backend.release_expired(KIND, &claim_id("reaper-c")).await?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-b", KIND).await?),
        named(&calls),
        "the released id, sent again, claims the due entries afresh"
    );
    Ok(())
}

pub async fn f295_a_claim_partly_acknowledged_returns_and_releases_only_what_is_left<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 3).await?;
    fixture.clock().set(claim_time())?;
    let claimed = repeatable(backend, "reaper-a", KIND).await?;
    assert_eq!(
        claimed_calls(&claimed),
        named(&calls),
        "the claim takes all"
    );
    let handled: Vec<Expired> = claimed.iter().take(1).cloned().collect();
    backend
        .ack_expired(KIND, &claim_id("reaper-a"), &ids(&handled))
        .await?;
    let left: Vec<NewCall> = calls
        .iter()
        .filter(|call| {
            !handled
                .iter()
                .any(|entry| *entry.subject() == ExpirySubject::Call(call.call_id))
        })
        .cloned()
        .collect();

    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-a", KIND).await?),
        named(&left),
        "a repeat returns the entries not acknowledged"
    );
    backend.release_expired(KIND, &claim_id("reaper-a")).await?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&left),
        "the release made due what was left, and the acknowledged entry stays gone"
    );
    Ok(())
}

pub async fn f296_claims_of_one_id_in_two_kinds_are_two_claims<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let deadline = later(conformance_start(), Duration::from_secs(5));
    let call = NewCall {
        timeout: Duration::from_secs(5),
        ..new_call(&create(), conformance_start())
    };
    backend.admit(call.clone()).await?;
    fixture.clock().set(later(deadline, ONE_MICROSECOND))?;
    let dispatch = repeatable(backend, "reaper-a", ExpiryKind::Dispatch).await?;
    let call_deadline = repeatable(backend, "reaper-a", ExpiryKind::CallDeadline).await?;
    assert_eq!(
        (dispatch.len(), call_deadline.len()),
        (1, 1),
        "each kind holds its own entry under the same id"
    );

    backend
        .release_expired(ExpiryKind::Dispatch, &claim_id("reaper-a"))
        .await?;
    assert_eq!(
        unrepeated_claim(backend, ExpiryKind::CallDeadline).await?,
        Vec::<String>::new(),
        "releasing the claim of one kind leaves the claim of the other kind hidden"
    );
    assert_eq!(
        repeatable(backend, "reaper-a", ExpiryKind::CallDeadline)
            .await?
            .len(),
        1,
        "and the other kind's claim still repeats"
    );
    assert_eq!(
        unrepeated_claim(backend, ExpiryKind::Dispatch).await?,
        vec![call.call_id.to_string()],
        "the released kind's entry is due"
    );
    Ok(())
}

pub async fn f297_fifty_parallel_reapers_claiming_by_id_return_every_due_entry_exactly_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const REAPERS: usize = 50;
    const DUE: usize = 40;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, DUE).await?;
    fixture.clock().set(claim_time())?;

    let claims = concurrently(
        (0..REAPERS)
            .map(|number| async move {
                backend
                    .claim_expired(claim_id(&format!("reaper-{number}")), KIND, 1, CLAIM_TTL)
                    .await
            })
            .collect(),
    )
    .await;
    let mut taken = Vec::new();
    for claim in claims {
        taken.extend(claim?);
    }
    assert_eq!(
        claimed_calls(&taken),
        named(&calls),
        "every due entry is claimed, none twice"
    );
    Ok(())
}

pub async fn f298_an_entry_its_transition_removed_after_the_claim_is_neither_returned_nor_brought_back<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let dispatched = admit_calls(backend, 1).await?;
    let left = admit_calls(backend, 1).await?;
    fixture.clock().set(claim_time())?;
    repeatable(backend, "reaper-a", KIND).await?;
    for call in &dispatched {
        backend
            .dispatch(
                &call.call_id,
                dispatch_to(
                    &group(GROUP),
                    later(conformance_start(), Duration::from_secs(60)),
                ),
            )
            .await?;
    }

    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-a", KIND).await?),
        named(&left),
        "a repeat returns only the entry whose call still needs the dispatch"
    );
    backend.release_expired(KIND, &claim_id("reaper-a")).await?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&left),
        "a release brings back no entry its transition removed"
    );
    Ok(())
}

pub async fn f304_an_entry_moved_back_to_due_and_claimed_by_another_claim_in_the_same_instant_is_that_claims_alone<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let leaving = node("1.0.0");
    backend.node_heartbeat(&leaving, NODE_TTL).await?;
    fixture.clock().set(later(conformance_start(), NODE_TTL))?;
    let kind = ExpiryKind::NodeLease;
    let subject = vec![(kind, ExpirySubject::Node(leaving.node_id))];

    let first = backend
        .claim_expired(claim_id("reaper-a"), kind, 100, CLAIM_TTL)
        .await?;
    assert_eq!(subjects(&first), subject, "the first claim takes the lease");
    backend.node_leave(&leaving.node_id).await?;
    let second = backend
        .claim_expired(claim_id("reaper-b"), kind, 100, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&second),
        subject,
        "the leave made the lease due again at once, and the second claim, in the same instant with the same ttl, takes it"
    );

    assert_eq!(
        backend
            .claim_expired(claim_id("reaper-a"), kind, 100, CLAIM_TTL)
            .await?,
        Vec::new(),
        "a repeat of the first claim does not return an entry another claim holds"
    );
    backend.release_expired(kind, &claim_id("reaper-a")).await?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), kind, 100, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "a release of the first claim does not make due an entry the second claim holds"
    );
    assert_eq!(
        subjects(
            &backend
                .claim_expired(claim_id("reaper-b"), kind, 100, CLAIM_TTL)
                .await?
        ),
        subject,
        "the second claim still holds it"
    );
    Ok(())
}

pub async fn f305_a_claim_whose_hold_lapsed_neither_releases_nor_repeats_the_entries_of_the_repeatable_claim_that_took_them<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 2).await?;
    fixture.clock().set(claim_time())?;
    repeatable(backend, "reaper-a", KIND).await?;

    let taken_at = later(claim_time(), CLAIM_TTL);
    fixture.clock().set(taken_at)?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-b", KIND).await?),
        named(&calls),
        "a second repeatable claim takes what the lapsed hold released"
    );
    fixture
        .clock()
        .set(later(taken_at, Duration::from_secs(1)))?;
    backend.release_expired(KIND, &claim_id("reaper-a")).await?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "the release of the lapsed claim makes nothing due"
    );
    assert_eq!(
        repeatable(backend, "reaper-a", KIND).await?,
        Vec::new(),
        "the lapsed id sent again claims afresh and finds nothing due, not the entries of the second claim"
    );
    fixture.clock().set(later(taken_at, CLAIM_TTL))?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        named(&calls),
        "neither the release nor the repeat of the lapsed claim touched the second claim's hold"
    );
    Ok(())
}

pub async fn f306_an_entry_moved_after_the_claim_is_neither_returned_by_a_repeat_nor_made_due_by_a_release<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let renewing = node("1.0.0");
    backend.node_heartbeat(&renewing, NODE_TTL).await?;
    let claimed_at = later(conformance_start(), NODE_TTL);
    fixture.clock().set(claimed_at)?;
    let kind = ExpiryKind::NodeLease;
    let subject = vec![(kind, ExpirySubject::Node(renewing.node_id))];
    let first = backend
        .claim_expired(claim_id("reaper-a"), kind, 100, CLAIM_TTL)
        .await?;
    assert_eq!(subjects(&first), subject, "the claim takes the lease");

    let renewed_at = later(claimed_at, Duration::from_secs(1));
    fixture.clock().set(renewed_at)?;
    backend.node_heartbeat(&renewing, NODE_TTL).await?;
    assert_eq!(
        backend
            .claim_expired(claim_id("reaper-a"), kind, 100, CLAIM_TTL)
            .await?,
        Vec::new(),
        "the heartbeat moved the lease: a repeat does not return it"
    );
    backend.release_expired(kind, &claim_id("reaper-a")).await?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), kind, 100, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "a release does not pull the moved lease to now"
    );
    fixture.clock().set(later(renewed_at, NODE_TTL))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), kind, 100, CLAIM_TTL)
                .await?
        ),
        subject,
        "the lease is due where the heartbeat put it"
    );
    Ok(())
}

pub async fn f333_an_acknowledgement_by_a_claim_whose_hold_lapsed_leaves_the_entry_another_claim_took<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admit_calls(backend, 1).await?;
    fixture.clock().set(claim_time())?;
    let lapsed = repeatable(backend, "reaper-lapsed", KIND).await?;
    assert_eq!(
        claimed_calls(&lapsed),
        named(&calls),
        "the first claim holds the entry"
    );

    fixture.clock().set(later(claim_time(), CLAIM_TTL))?;
    let taken = repeatable(backend, "reaper-taker", KIND).await?;
    assert_eq!(
        claimed_calls(&taken),
        named(&calls),
        "the second claim takes the entry once the first claim's hold lapsed"
    );

    backend
        .ack_expired(KIND, &claim_id("reaper-lapsed"), &ids(&lapsed))
        .await?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-taker", KIND).await?),
        named(&calls),
        "the acknowledgement of the claim whose hold lapsed leaves the entry the second claim holds"
    );

    backend
        .ack_expired(KIND, &claim_id("reaper-taker"), &ids(&taken))
        .await?;
    assert_eq!(
        claimed_calls(&repeatable(backend, "reaper-taker", KIND).await?),
        Vec::<String>::new(),
        "the acknowledgement of the claim that holds the entry removes it"
    );
    fixture
        .clock()
        .set(later(later(claim_time(), CLAIM_TTL), CLAIM_TTL))?;
    assert_eq!(
        unrepeated_claim(backend, KIND).await?,
        Vec::<String>::new(),
        "the removed entry does not come due again"
    );
    Ok(())
}
