//! What the shard that anchors a claim id owes the routers that send the claim: one send of a claim id at a time,
//! and a mark that only its owner changes. Each scenario runs on one shard of an adapter that has no other
//! reader of the mark, and is called by the adapter's own tests.

use std::time::Duration;

use ostrel_values::NodeId;

use super::ConformanceError;
use crate::types::{AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClaimId};
use crate::{ManualClock, ShardIndex, ShardableBackend};

const LEASE: Duration = Duration::from_secs(30);
const RETENTION: Duration = Duration::from_secs(120);

fn claim(text: &str) -> Result<AnchoredClaim, ConformanceError> {
    ClaimId::try_from(text)
        .map(AnchoredClaim::Invocations)
        .map_err(|_unused| ConformanceError::Setup {
            what: "a claim id of the scenario",
        })
}

fn owner() -> AnchorOwner {
    AnchorOwner::of_router(&NodeId::generate())
}

async fn open<B: ShardableBackend>(
    shard: &B,
    claim: &AnchoredClaim,
    by: &AnchorOwner,
) -> Result<AnchorOpening, ConformanceError> {
    Ok(shard.open_claim_anchor(claim, by, LEASE, RETENTION).await?)
}

async fn settle<B: ShardableBackend>(
    shard: &B,
    claim: &AnchoredClaim,
    by: &AnchorOwner,
    to: ClaimAnchor,
) -> Result<(), ConformanceError> {
    Ok(shard.settle_claim_anchor(claim, by, to, RETENTION).await?)
}

pub async fn a_mark_in_the_lease_of_another_owner_is_occupied_and_unchanged<B: ShardableBackend>(
    shard: &B,
    _clock: &ManualClock,
) -> Result<(), ConformanceError> {
    let claim = claim("anchor-occupied")?;
    let (first, second) = (owner(), owner());

    assert_eq!(
        open(shard, &claim, &first).await?,
        AnchorOpening::Opened(ClaimAnchor::Absent)
    );
    assert_eq!(open(shard, &claim, &second).await?, AnchorOpening::Occupied);
    assert_eq!(
        open(shard, &claim, &second).await?,
        AnchorOpening::Occupied,
        "asking again changes nothing"
    );
    settle(shard, &claim, &first, ClaimAnchor::Held(ShardIndex::new(2))).await?;
    assert_eq!(
        open(shard, &claim, &second).await?,
        AnchorOpening::Opened(ClaimAnchor::Held(ShardIndex::new(2))),
        "the owner that settled gave the mark up"
    );

    Ok(())
}

pub async fn the_owner_that_opens_its_mark_again_finds_it_open_and_keeps_it<B: ShardableBackend>(
    shard: &B,
    _clock: &ManualClock,
) -> Result<(), ConformanceError> {
    let claim = claim("anchor-reopened")?;
    let (first, second) = (owner(), owner());

    open(shard, &claim, &first).await?;

    assert_eq!(
        open(shard, &claim, &first).await?,
        AnchorOpening::Opened(ClaimAnchor::Open)
    );
    assert_eq!(open(shard, &claim, &second).await?, AnchorOpening::Occupied);

    Ok(())
}

pub async fn a_settle_by_an_owner_that_does_not_hold_the_mark_changes_nothing<
    B: ShardableBackend,
>(
    shard: &B,
    _clock: &ManualClock,
) -> Result<(), ConformanceError> {
    let held = claim("anchor-settled-by-a-stranger-held")?;
    let open_one = claim("anchor-settled-by-a-stranger-open")?;
    let (winner, loser) = (owner(), owner());
    open(shard, &held, &winner).await?;
    settle(shard, &held, &winner, ClaimAnchor::Held(ShardIndex::new(1))).await?;
    open(shard, &open_one, &winner).await?;

    settle(shard, &held, &loser, ClaimAnchor::Absent).await?;
    settle(shard, &held, &loser, ClaimAnchor::Held(ShardIndex::new(3))).await?;
    settle(shard, &open_one, &loser, ClaimAnchor::Absent).await?;
    settle(
        shard,
        &open_one,
        &loser,
        ClaimAnchor::Held(ShardIndex::new(3)),
    )
    .await?;

    assert_eq!(
        open(shard, &held, &loser).await?,
        AnchorOpening::Opened(ClaimAnchor::Held(ShardIndex::new(1))),
        "a settled mark is not changed by one that never held it"
    );
    assert_eq!(
        open(shard, &open_one, &loser).await?,
        AnchorOpening::Occupied,
        "a mark still held is not changed by another owner's settle"
    );
    settle(
        shard,
        &open_one,
        &winner,
        ClaimAnchor::Held(ShardIndex::new(2)),
    )
    .await?;
    assert_eq!(
        open(shard, &open_one, &loser).await?,
        AnchorOpening::Opened(ClaimAnchor::Held(ShardIndex::new(2)))
    );

    Ok(())
}

pub async fn a_mark_whose_lease_has_passed_is_taken_over_and_its_late_settle_changes_nothing<
    B: ShardableBackend,
>(
    shard: &B,
    clock: &ManualClock,
) -> Result<(), ConformanceError> {
    let claim = claim("anchor-taken-over")?;
    let (lapsed, taker) = (owner(), owner());
    open(shard, &claim, &lapsed).await?;
    clock.advance(LEASE)?;

    assert_eq!(
        open(shard, &claim, &taker).await?,
        AnchorOpening::Opened(ClaimAnchor::Open),
        "what the lapsed send left is that any shard may hold entries"
    );
    settle(shard, &claim, &lapsed, ClaimAnchor::Absent).await?;
    assert_eq!(
        open(shard, &claim, &lapsed).await?,
        AnchorOpening::Occupied,
        "the late settle of the lapsed owner did not remove the mark of the one that took it over"
    );
    settle(shard, &claim, &taker, ClaimAnchor::Held(ShardIndex::new(1))).await?;
    assert_eq!(
        open(shard, &claim, &lapsed).await?,
        AnchorOpening::Opened(ClaimAnchor::Held(ShardIndex::new(1)))
    );

    Ok(())
}

pub async fn an_owner_whose_lease_has_passed_settles_its_mark_while_no_one_has_taken_it<
    B: ShardableBackend,
>(
    shard: &B,
    clock: &ManualClock,
) -> Result<(), ConformanceError> {
    let claim = claim("anchor-settled-late")?;
    let (slow, next) = (owner(), owner());
    open(shard, &claim, &slow).await?;
    clock.advance(LEASE)?;

    settle(shard, &claim, &slow, ClaimAnchor::Held(ShardIndex::new(2))).await?;

    assert_eq!(
        open(shard, &claim, &next).await?,
        AnchorOpening::Opened(ClaimAnchor::Held(ShardIndex::new(2)))
    );

    Ok(())
}

pub async fn a_mark_over_a_settled_one_answers_it_and_is_occupied_until_its_owner_settles<
    B: ShardableBackend,
>(
    shard: &B,
    _clock: &ManualClock,
) -> Result<(), ConformanceError> {
    let claim = claim("anchor-over-a-settled-mark")?;
    let (first, second, third) = (owner(), owner(), owner());
    open(shard, &claim, &first).await?;
    settle(shard, &claim, &first, ClaimAnchor::Held(ShardIndex::new(1))).await?;

    assert_eq!(
        open(shard, &claim, &second).await?,
        AnchorOpening::Opened(ClaimAnchor::Held(ShardIndex::new(1)))
    );
    assert_eq!(
        open(shard, &claim, &third).await?,
        AnchorOpening::Occupied,
        "the send that found the claim held somewhere now owns the mark"
    );
    settle(shard, &claim, &second, ClaimAnchor::Absent).await?;
    assert_eq!(
        open(shard, &claim, &third).await?,
        AnchorOpening::Opened(ClaimAnchor::Absent),
        "an owner that found nothing began nothing and removed its mark"
    );

    Ok(())
}

pub async fn a_mark_that_was_removed_and_one_whose_retention_has_passed_are_free_to_open<
    B: ShardableBackend,
>(
    shard: &B,
    clock: &ManualClock,
) -> Result<(), ConformanceError> {
    let removed = claim("anchor-removed")?;
    let forgotten = claim("anchor-forgotten")?;
    let (first, second) = (owner(), owner());
    open(shard, &removed, &first).await?;
    settle(shard, &removed, &first, ClaimAnchor::Absent).await?;
    open(shard, &forgotten, &first).await?;
    settle(
        shard,
        &forgotten,
        &first,
        ClaimAnchor::Held(ShardIndex::new(2)),
    )
    .await?;
    clock.advance(RETENTION)?;

    assert_eq!(
        open(shard, &removed, &second).await?,
        AnchorOpening::Opened(ClaimAnchor::Absent)
    );
    assert_eq!(
        open(shard, &forgotten, &second).await?,
        AnchorOpening::Opened(ClaimAnchor::Absent)
    );

    Ok(())
}
