use ostrel_backend::BackendError;
use ostrel_backend::types::{CallState, RevisionNumber, Seq};
use ostrel_gateway_proto::identifiers::ContractPackage;

use super::*;
use crate::contract_descriptor::test_support::{op, package, pool_of};
use crate::latest_revisions::LatestRevisions;
use crate::pipeline::test_support::{V1, V1_ADDITIVE, orders_set, rules};
use crate::test_backend::{FakeBackend, revision_write};

const CANCEL: &str = "acme.orders.v1.Orders/Cancel";
const CREATE: &str = "acme.orders.v1.Orders/Create";

fn holding_orders() -> (FakeBackend, LatestRevisions) {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    (backend, LatestRevisions::new(rules()))
}

fn billing_write(messages: &str) -> ostrel_backend::types::RevisionWrite {
    let set = pool_of(&[(
        "acme/billing/v1/billing.proto",
        &format!("syntax = \"proto3\";\npackage acme.billing.v1;\n{messages}"),
    )])
    .encode_to_vec();
    revision_write(&"acme.billing.v1".parse::<ContractPackage>().unwrap(), &set)
}

async fn delete(
    backend: &FakeBackend,
    revisions: &LatestRevisions,
) -> Result<ContractDeleted, DeleteError> {
    delete_contract(backend, revisions, &package()).await
}

fn revision(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

#[tokio::test]
async fn a_contract_none_of_whose_ops_is_in_use_is_deleted_with_all_its_revisions() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());

    let deleted = delete(&backend, &revisions).await.unwrap();

    assert_eq!(
        deleted,
        ContractDeleted {
            revision: revision(2),
            made: true,
        }
    );
    assert_eq!(backend.stored_revisions(&package()), Vec::new());
}

#[tokio::test]
async fn the_node_that_deleted_it_no_longer_holds_the_contract_when_the_deletion_returns() {
    let (backend, revisions) = holding_orders();
    revisions.sync(&backend).await.unwrap();
    assert!(revisions.contract(&package()).is_some());

    delete(&backend, &revisions).await.unwrap();

    assert!(revisions.contract(&package()).is_none());
}

#[tokio::test]
async fn a_package_the_node_does_not_hold_is_not_found_and_nothing_is_written() {
    let backend = FakeBackend::new();
    let revisions = LatestRevisions::new(rules());
    let before = backend.seq();

    let refused = delete(&backend, &revisions).await;

    assert!(matches!(refused, Err(DeleteError::NotFound)), "{refused:?}");
    assert_eq!(backend.seq(), before);
}

#[tokio::test]
async fn a_contract_with_a_live_registration_on_one_op_is_refused_naming_that_op() {
    for in_use in [CANCEL, CREATE] {
        let (backend, revisions) = holding_orders();
        backend.add_member(&op(in_use), "eu");

        let refused = delete(&backend, &revisions).await;

        let Err(DeleteError::InUse { ops }) = refused else {
            panic!("{in_use}: {refused:?}");
        };
        assert_eq!(ops, vec![op(in_use)], "{in_use}");
        assert_eq!(backend.stored_revisions(&package()).len(), 1, "{in_use}");
    }
}

#[tokio::test]
async fn a_contract_with_a_non_terminal_call_on_an_op_is_refused_and_a_finished_call_is_not_in_use()
{
    for state in [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Backoff,
    ] {
        let (backend, revisions) = holding_orders();
        backend.add_call(&op(CREATE), state);

        let refused = delete(&backend, &revisions).await;

        let Err(DeleteError::InUse { ops }) = refused else {
            panic!("{state:?}: {refused:?}");
        };
        assert_eq!(ops, vec![op(CREATE)], "{state:?}");
    }
    let (backend, revisions) = holding_orders();
    backend.add_call(&op(CREATE), CallState::Completed);

    let deleted = delete(&backend, &revisions).await;

    assert!(deleted.is_ok(), "{deleted:?}");
}

#[tokio::test]
async fn every_op_in_use_is_named_in_the_order_of_the_ops() {
    let (backend, revisions) = holding_orders();
    backend.add_call(&op(CREATE), CallState::Running);
    backend.add_member(&op(CANCEL), "eu");

    let refused = delete(&backend, &revisions).await;

    let Err(DeleteError::InUse { ops }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(ops, vec![op(CANCEL), op(CREATE)]);
}

#[tokio::test]
async fn a_push_by_another_node_between_the_read_and_the_deletion_is_followed_once() {
    let (backend, revisions) = holding_orders();
    backend.interleave_before_put(billing_write("message A {}"));

    let deleted = delete(&backend, &revisions).await;

    assert!(deleted.is_ok(), "{deleted:?}");
    assert_eq!(backend.stored_revisions(&package()), Vec::new());
}

#[tokio::test]
async fn a_second_change_by_another_node_is_a_conflict_and_the_contract_stays() {
    let (backend, revisions) = holding_orders();
    backend.interleave_before_put(billing_write("message A {}"));
    backend.interleave_before_put(billing_write("message B {}"));

    let refused = delete(&backend, &revisions).await;

    let Err(DeleteError::Conflict { current }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(current, backend.seq());
    assert_ne!(current, Seq::ZERO);
    assert_eq!(backend.stored_revisions(&package()).len(), 1);
}

#[tokio::test]
async fn a_deletion_of_more_ops_than_the_backend_bounds_is_refused_naming_both_counts_and_the_contract_stays()
 {
    let (backend, revisions) = holding_orders();
    backend.bound_deletions_to(1);

    let refused = delete(&backend, &revisions).await;

    let Err(error @ DeleteError::TooManyOps { ops: 2, budget: 1 }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(
        error.to_string(),
        "a deletion of 2 ops is more than the 1 that its closures are bounded for"
    );
    assert_eq!(backend.stored_revisions(&package()).len(), 1);
}

#[tokio::test]
async fn a_backend_that_did_not_take_the_deletion_fails_it_and_the_contract_stays() {
    let (backend, revisions) = holding_orders();
    backend.refuse_next_delete_contract();

    let refused = delete(&backend, &revisions).await;

    assert!(
        matches!(
            refused,
            Err(DeleteError::Backend(BackendError::NotExecuted { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(backend.stored_revisions(&package()).len(), 1);
}

#[tokio::test]
async fn a_contract_another_node_deleted_meanwhile_is_deleted_by_that_node_and_not_by_this_one() {
    let (backend, revisions) = holding_orders();
    backend.delete_before_the_next_delete_contract();

    let deleted = delete(&backend, &revisions).await;

    assert_eq!(
        deleted.unwrap(),
        ContractDeleted {
            revision: revision(1),
            made: false,
        }
    );
    assert_eq!(backend.stored_revisions(&package()), Vec::new());
}

fn holding_the_first_revision() -> (FakeBackend, LatestRevisions) {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    (backend, LatestRevisions::new(rules()))
}

#[tokio::test]
async fn a_push_of_the_same_contract_that_adds_an_op_in_use_between_the_read_and_the_deletion_is_asked_about_again()
 {
    let (backend, revisions) = holding_the_first_revision();
    backend.add_member(&op(CANCEL), "eu");
    backend.interleave_before_put(revision_write(&package(), &orders_set(V1_ADDITIVE)));

    let refused = delete(&backend, &revisions).await;

    let Err(DeleteError::InUse { ops }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(ops, vec![op(CANCEL)]);
    assert_eq!(backend.stored_revisions(&package()).len(), 2);
}

#[tokio::test]
async fn a_push_of_the_same_contract_between_the_read_and_the_deletion_is_deleted_with_its_revision()
 {
    let (backend, revisions) = holding_the_first_revision();
    backend.interleave_before_put(revision_write(&package(), &orders_set(V1_ADDITIVE)));

    let deleted = delete(&backend, &revisions).await;

    assert_eq!(
        deleted.unwrap(),
        ContractDeleted {
            revision: revision(2),
            made: true,
        }
    );
    assert_eq!(backend.stored_revisions(&package()), Vec::new());
}

#[tokio::test]
async fn a_deletion_whose_read_back_failed_is_still_a_deletion_and_the_node_follows_it_later() {
    let (backend, revisions) = holding_orders();
    backend.fail_contracts_reads_after_the_next_write(1);

    let deleted = delete(&backend, &revisions).await;

    assert_eq!(
        deleted.unwrap(),
        ContractDeleted {
            revision: revision(1),
            made: true,
        }
    );
    assert_eq!(backend.stored_revisions(&package()), Vec::new());
    assert!(
        revisions.contract(&package()).is_some(),
        "the node has not read the deletion back yet"
    );
}
