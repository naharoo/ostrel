use ostrel_backend::ShardIndex;
use ostrel_backend::types::{
    AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClaimId, ExpiryKind,
};
use ostrel_values::NodeId;

use super::*;
use crate::state::test_support::ts;

fn invocations(text: &str) -> AnchoredClaim {
    AnchoredClaim::Invocations(ClaimId::try_from(text).unwrap())
}

fn owner() -> AnchorOwner {
    AnchorOwner::of_router(&NodeId::generate())
}

/// Opens with a lease that ends at 50 and a mark that ends at `ends`, at time `now`.
fn open(
    anchors: &mut ClaimAnchorsState,
    claim: &AnchoredClaim,
    by: &AnchorOwner,
    ends: i64,
    now: i64,
) -> AnchorOpening {
    anchors.open(claim, by, ts(50), ts(ends), ts(now))
}

fn opened(anchor: ClaimAnchor) -> AnchorOpening {
    AnchorOpening::Opened(anchor)
}

#[test]
fn a_claim_nobody_recorded_is_absent_and_is_held_open_by_the_one_that_asked() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    let (first, second) = (owner(), owner());

    assert_eq!(
        open(&mut anchors, &claim, &first, 100, 0),
        opened(ClaimAnchor::Absent)
    );
    assert_eq!(
        open(&mut anchors, &claim, &second, 200, 1),
        AnchorOpening::Occupied
    );
    assert_eq!(
        open(&mut anchors, &claim, &first, 200, 1),
        opened(ClaimAnchor::Open),
        "the owner finds its own mark open"
    );
}

#[test]
fn a_settled_claim_answers_where_its_entries_are_and_the_next_opener_holds_it() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    let (first, second) = (owner(), owner());
    open(&mut anchors, &claim, &first, 100, 0);
    anchors.settle(
        &claim,
        &first,
        ClaimAnchor::Held(ShardIndex::new(2)),
        ts(100),
        ts(1),
    );

    assert_eq!(
        open(&mut anchors, &claim, &second, 500, 2),
        opened(ClaimAnchor::Held(ShardIndex::new(2)))
    );
    assert_eq!(
        open(&mut anchors, &claim, &first, 500, 3),
        AnchorOpening::Occupied
    );
}

#[test]
fn settling_as_absent_removes_the_mark_of_its_owner() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    let (first, second) = (owner(), owner());
    open(&mut anchors, &claim, &first, 100, 0);
    anchors.settle(&claim, &first, ClaimAnchor::Absent, ts(100), ts(1));

    assert_eq!(
        open(&mut anchors, &claim, &second, 100, 2),
        opened(ClaimAnchor::Absent)
    );
}

#[test]
fn a_settle_by_another_owner_or_of_a_claim_nobody_holds_changes_nothing() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    let (first, stranger) = (owner(), owner());
    anchors.settle(&claim, &stranger, ClaimAnchor::Open, ts(100), ts(0));
    open(&mut anchors, &claim, &first, 100, 1);

    anchors.settle(&claim, &stranger, ClaimAnchor::Absent, ts(100), ts(2));

    assert_eq!(
        open(&mut anchors, &claim, &stranger, 100, 3),
        AnchorOpening::Occupied
    );
    assert_eq!(
        open(&mut anchors, &claim, &first, 100, 3),
        opened(ClaimAnchor::Open),
        "nothing was written for the claim nobody held, and the held one stayed"
    );
}

#[test]
fn a_mark_whose_lease_has_passed_is_opened_by_another_owner_and_found_open() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    let (lapsed, taker) = (owner(), owner());
    open(&mut anchors, &claim, &lapsed, 100, 0);

    assert_eq!(
        open(&mut anchors, &claim, &taker, 100, 49),
        AnchorOpening::Occupied,
        "one before the end of the lease"
    );
    assert_eq!(
        open(&mut anchors, &claim, &taker, 100, 50),
        opened(ClaimAnchor::Open),
        "at the end of the lease"
    );
}

#[test]
fn a_mark_is_forgotten_when_it_ends_not_before() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    let (first, second) = (owner(), owner());
    open(&mut anchors, &claim, &first, 100, 0);
    anchors.settle(&claim, &first, ClaimAnchor::Open, ts(100), ts(1));

    assert_eq!(
        open(&mut anchors, &claim, &second, 300, 99),
        opened(ClaimAnchor::Open)
    );
    anchors.settle(&claim, &second, ClaimAnchor::Open, ts(100), ts(99));
    assert_eq!(
        open(&mut anchors, &claim, &first, 300, 100),
        opened(ClaimAnchor::Absent)
    );
}

#[test]
fn the_claims_of_two_steps_and_two_kinds_are_anchored_apart() {
    let mut anchors = ClaimAnchorsState::default();
    let id = ClaimId::try_from("a").unwrap();
    let steps = [
        AnchoredClaim::Invocations(id.clone()),
        AnchoredClaim::Expired(ExpiryKind::Dispatch, id.clone()),
        AnchoredClaim::Expired(ExpiryKind::Queue, id),
    ];
    let (first, second) = (owner(), owner());
    open(&mut anchors, &steps[0], &first, 100, 0);

    assert_eq!(
        open(&mut anchors, &steps[1], &second, 100, 1),
        opened(ClaimAnchor::Absent)
    );
    assert_eq!(
        open(&mut anchors, &steps[2], &second, 100, 1),
        opened(ClaimAnchor::Absent)
    );
    assert_eq!(
        open(&mut anchors, &steps[0], &first, 100, 1),
        opened(ClaimAnchor::Open)
    );
}
