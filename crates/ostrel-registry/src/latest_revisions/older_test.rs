use ostrel_backend::types::RevisionNumber;
use ostrel_gateway_proto::identifiers::ContractPackage;

use super::*;
use crate::contract_descriptor::test_support::package;
use crate::pipeline::test_support::{V1, orders_set, rules};
use crate::test_backend::{FakeBackend, revision_write};

fn revision(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

fn key(number: u32) -> Key {
    (package(), revision(number))
}

fn elsewhere(number: u32) -> Key {
    (
        "acme.billing.v1".parse::<ContractPackage>().unwrap(),
        revision(number),
    )
}

async fn loaded() -> Arc<LoadedRevision> {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    let revisions = super::super::LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();
    revisions.contract(&package()).unwrap()
}

#[test]
fn nothing_is_known_of_a_revision_nobody_remembered() {
    let older = OlderRevisions::new(2);

    assert!(older.get(&key(1)).is_none());
    assert_eq!(older.len(), 0);
}

#[test]
fn a_revision_the_node_cannot_read_is_remembered_as_one() {
    let mut older = OlderRevisions::new(2);

    assert!(older.remember(key(1), None, older.generation()).is_none());

    assert_eq!(older.get(&key(1)).map(|known| known.is_none()), Some(true));
    assert_eq!(older.len(), 1);
}

#[tokio::test]
async fn a_loaded_revision_is_remembered_and_the_first_one_remembered_wins() {
    let mut older = OlderRevisions::new(2);
    let first = loaded().await;
    let second = loaded().await;

    let kept = older.remember(key(1), Some(Arc::clone(&first)), older.generation());
    let raced = older.remember(key(1), Some(second), older.generation());

    assert!(Arc::ptr_eq(&kept.unwrap(), &first));
    assert!(Arc::ptr_eq(&raced.unwrap(), &first));
    assert_eq!(older.len(), 1);
}

#[test]
fn a_finding_that_a_revision_cannot_be_read_is_not_replaced_by_a_later_one() {
    let mut older = OlderRevisions::new(2);
    older.remember(key(1), None, older.generation());

    assert!(older.remember(key(1), None, older.generation()).is_none());
    assert_eq!(older.len(), 1);
}

#[test]
fn the_revision_remembered_longest_is_forgotten_first_at_capacity() {
    let mut older = OlderRevisions::new(2);
    older.remember(key(1), None, older.generation());
    older.remember(key(2), None, older.generation());

    older.remember(key(3), None, older.generation());

    assert_eq!(older.len(), 2);
    assert!(older.get(&key(1)).is_none(), "the oldest entry went");
    assert!(older.get(&key(2)).is_some());
    assert!(older.get(&key(3)).is_some());
}

#[test]
fn one_revision_under_capacity_forgets_nothing() {
    let mut older = OlderRevisions::new(2);
    older.remember(key(1), None, older.generation());

    older.remember(key(2), None, older.generation());

    assert_eq!(older.len(), 2);
    assert!(older.get(&key(1)).is_some());
}

#[test]
fn what_is_remembered_again_after_it_was_forgotten_is_the_newest() {
    let mut older = OlderRevisions::new(2);
    older.remember(key(1), None, older.generation());
    older.remember(key(2), None, older.generation());
    older.remember(key(3), None, older.generation());

    older.remember(key(1), None, older.generation());

    assert!(older.get(&key(2)).is_none());
    assert!(older.get(&key(1)).is_some());
    assert!(older.get(&key(3)).is_some());
}

#[test]
fn the_revisions_of_one_contract_are_forgotten_and_the_others_stay() {
    let mut older = OlderRevisions::new(8);
    older.remember(key(1), None, older.generation());
    older.remember(elsewhere(1), None, older.generation());
    older.remember(key(2), None, older.generation());

    older.forget_package(&package());

    assert_eq!(older.len(), 1);
    assert!(older.get(&elsewhere(1)).is_some());
}

#[test]
fn a_forgotten_contract_leaves_room_for_the_next_revisions() {
    let mut older = OlderRevisions::new(2);
    older.remember(key(1), None, older.generation());
    older.remember(elsewhere(1), None, older.generation());
    older.forget_package(&package());

    older.remember(key(2), None, older.generation());

    assert_eq!(older.len(), 2);
    assert!(
        older.get(&elsewhere(1)).is_some(),
        "nothing was forgotten for room"
    );
}

#[test]
fn clearing_forgets_every_revision() {
    let mut older = OlderRevisions::new(2);
    older.remember(key(1), None, older.generation());
    older.remember(key(2), None, older.generation());

    older.clear();
    older.remember(key(3), None, older.generation());
    older.remember(key(4), None, older.generation());

    assert_eq!(older.len(), 2);
    assert!(older.get(&key(1)).is_none());
}

#[test]
fn a_node_remembers_two_hundred_and_fifty_six_revisions() {
    assert_eq!(CAPACITY, 256);
}

#[test]
fn a_read_that_began_before_a_package_was_forgotten_is_given_back_and_not_remembered() {
    let mut older = OlderRevisions::new(4);
    let began_at = older.generation();

    older.forget_package(&key(1).0);
    let answered = older.remember(key(1), None, began_at);

    assert!(answered.is_none());
    assert_eq!(older.len(), 0, "the late answer is not remembered");
}

#[test]
fn a_read_that_began_before_everything_was_cleared_is_given_back_and_not_remembered() {
    let mut older = OlderRevisions::new(4);
    let began_at = older.generation();

    older.clear();
    older.remember(key(1), None, began_at);

    assert_eq!(older.len(), 0);
}

#[test]
fn a_read_that_began_after_the_last_drop_is_remembered() {
    let mut older = OlderRevisions::new(4);
    older.forget_package(&key(1).0);
    older.clear();
    let began_at = older.generation();

    older.remember(key(1), None, began_at);

    assert_eq!(older.len(), 1);
}
