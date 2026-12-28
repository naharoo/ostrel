use ostrel_backend::types::ClaimId;

use super::*;
use crate::state::test_support::{create, group, ts};

fn holder(text: &str) -> ClaimId {
    ClaimId::try_from(text).unwrap()
}

#[test]
fn a_lock_is_refused_to_a_second_holder_until_the_first_gave_it_up() {
    let mut locks = GroupLocksState::default();
    let (op, workers) = (create(), group("workers"));

    assert!(locks.lock(&op, &workers, &holder("a"), ts(100), ts(0)));
    assert!(!locks.lock(&op, &workers, &holder("b"), ts(100), ts(10)));
    locks.unlock(&op, &workers, &holder("a"));

    assert!(locks.lock(&op, &workers, &holder("b"), ts(100), ts(10)));
}

#[test]
fn a_lock_whose_lease_lapsed_is_taken_by_the_next_holder() {
    let mut locks = GroupLocksState::default();
    let (op, workers) = (create(), group("workers"));
    assert!(locks.lock(&op, &workers, &holder("a"), ts(100), ts(0)));

    assert!(!locks.lock(&op, &workers, &holder("b"), ts(200), ts(99)));
    assert!(locks.lock(&op, &workers, &holder("b"), ts(200), ts(100)));
}

#[test]
fn the_holder_asking_again_keeps_the_lock_and_moves_its_end() {
    let mut locks = GroupLocksState::default();
    let (op, workers) = (create(), group("workers"));
    assert!(locks.lock(&op, &workers, &holder("a"), ts(100), ts(0)));

    assert!(locks.lock(&op, &workers, &holder("a"), ts(300), ts(50)));
    assert!(!locks.lock(&op, &workers, &holder("b"), ts(400), ts(200)));
}

#[test]
fn giving_up_a_lock_someone_else_holds_changes_nothing() {
    let mut locks = GroupLocksState::default();
    let (op, workers) = (create(), group("workers"));
    assert!(locks.lock(&op, &workers, &holder("a"), ts(100), ts(0)));

    locks.unlock(&op, &workers, &holder("b"));

    assert!(!locks.lock(&op, &workers, &holder("b"), ts(100), ts(10)));
}

#[test]
fn locks_of_other_ops_and_groups_are_independent() {
    let mut locks = GroupLocksState::default();
    let other = crate::state::test_support::op("acme.orders.v1.Orders/Cancel");
    assert!(locks.lock(&create(), &group("workers"), &holder("a"), ts(100), ts(0)));

    assert!(locks.lock(&other, &group("workers"), &holder("b"), ts(100), ts(0)));
    assert!(locks.lock(&create(), &group("others"), &holder("c"), ts(100), ts(0)));
}
