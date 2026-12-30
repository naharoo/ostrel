use std::collections::BTreeSet;

use bytes::Bytes;
use ostrel_backend::types::{ClosureOwner, ContractDeletion, PutRevision, RevisionWrite, Seq};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::NodeId;

use super::super::State;
use super::super::test_support::{create, ts};
use super::ClosedDeletion;

fn orders() -> ContractPackage {
    "acme.orders.v1".parse().unwrap()
}

fn the_ops() -> BTreeSet<OpId> {
    BTreeSet::from([create()])
}

fn a_state_that_holds_the_contract() -> State {
    let mut state = State::default();
    state
        .contracts
        .put_revision(
            RevisionWrite {
                package: orders(),
                content_hash: format!("sha256:{:1<64}", "").parse().unwrap(),
                descriptor_set: Bytes::from_static(b"one"),
                pushed_by: "admin".to_owned(),
                forced: false,
                change_summary: String::new(),
            },
            Seq::from(0),
            ts(1),
        )
        .unwrap();
    state
}

#[test]
fn a_deletion_under_a_closure_that_lapsed_writes_nothing() {
    let mut state = a_state_that_holds_the_contract();
    let owner = ClosureOwner::of_deletion(&NodeId::generate());
    state
        .op_closures
        .close(&owner, the_ops(), ts(2_000), ts(1_000));

    let answered = state
        .delete_contract_under_closure(&owner, ts(2_000), &orders(), Seq::from(1), &the_ops())
        .unwrap();

    assert_eq!(answered, ClosedDeletion::Lapsed);
    assert_eq!(state.contracts.revisions(&orders()).len(), 1);
}

#[test]
fn a_deletion_under_a_closure_that_holds_is_written() {
    let mut state = a_state_that_holds_the_contract();
    let owner = ClosureOwner::of_deletion(&NodeId::generate());
    state
        .op_closures
        .close(&owner, the_ops(), ts(2_000), ts(1_000));

    let answered = state
        .delete_contract_under_closure(&owner, ts(1_999), &orders(), Seq::from(1), &the_ops())
        .unwrap();

    assert!(matches!(
        answered,
        ClosedDeletion::Done(ContractDeletion::Decided(PutRevision::Written { .. }))
    ));
    assert_eq!(state.contracts.revisions(&orders()).len(), 0);
}

#[test]
fn a_deletion_under_the_closure_of_another_owner_writes_nothing() {
    let mut state = a_state_that_holds_the_contract();
    let rival = ClosureOwner::of_deletion(&NodeId::generate());
    state
        .op_closures
        .close(&rival, the_ops(), ts(2_000), ts(1_000));

    let answered = state
        .delete_contract_under_closure(
            &ClosureOwner::of_deletion(&NodeId::generate()),
            ts(1_500),
            &orders(),
            Seq::from(1),
            &the_ops(),
        )
        .unwrap();

    assert_eq!(answered, ClosedDeletion::Lapsed);
    assert_eq!(state.contracts.revisions(&orders()).len(), 1);
}
