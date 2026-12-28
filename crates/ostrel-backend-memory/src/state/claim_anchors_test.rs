use ostrel_backend::ShardIndex;
use ostrel_backend::types::{AnchoredClaim, ClaimAnchor, ClaimId, ExpiryKind};

use super::*;
use crate::state::test_support::ts;

fn invocations(text: &str) -> AnchoredClaim {
    AnchoredClaim::Invocations(ClaimId::try_from(text).unwrap())
}

#[test]
fn a_claim_nobody_recorded_is_absent_and_is_open_from_then_on() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");

    assert_eq!(
        anchors.open(&claim, ts(100), ts(0)),
        ClaimAnchor::Absent,
        "the first asking finds nothing"
    );
    assert_eq!(anchors.open(&claim, ts(200), ts(1)), ClaimAnchor::Open);
}

#[test]
fn a_settled_claim_answers_where_its_entries_are_and_asking_does_not_change_it() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    anchors.open(&claim, ts(100), ts(0));
    anchors.settle(
        &claim,
        ClaimAnchor::Held(ShardIndex::new(2)),
        ts(100),
        ts(1),
    );

    assert_eq!(
        anchors.open(&claim, ts(500), ts(2)),
        ClaimAnchor::Held(ShardIndex::new(2))
    );
    assert_eq!(
        anchors.open(&claim, ts(500), ts(100)),
        ClaimAnchor::Absent,
        "an answered mark keeps the end it was settled with"
    );
}

#[test]
fn settling_as_absent_removes_the_mark() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    anchors.open(&claim, ts(100), ts(0));
    anchors.settle(&claim, ClaimAnchor::Absent, ts(100), ts(1));

    assert_eq!(anchors.open(&claim, ts(100), ts(2)), ClaimAnchor::Absent);
}

#[test]
fn a_mark_is_forgotten_when_it_ends_not_before() {
    let mut anchors = ClaimAnchorsState::default();
    let claim = invocations("a");
    anchors.open(&claim, ts(100), ts(0));

    assert_eq!(anchors.open(&claim, ts(300), ts(99)), ClaimAnchor::Open);
    assert_eq!(anchors.open(&claim, ts(300), ts(100)), ClaimAnchor::Absent);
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
    anchors.open(&steps[0], ts(100), ts(0));

    assert_eq!(anchors.open(&steps[1], ts(100), ts(1)), ClaimAnchor::Absent);
    assert_eq!(anchors.open(&steps[2], ts(100), ts(1)), ClaimAnchor::Absent);
    assert_eq!(anchors.open(&steps[0], ts(100), ts(1)), ClaimAnchor::Open);
}
