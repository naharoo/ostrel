//! The steps of a contract deletion that spans shards, each held open at the write while a call of the contract's
//! op is admitted, or a shard cannot be asked.

use std::collections::BTreeSet;

use bytes::Bytes;
use ostrel_backend::types::{
    Admission, CallFilter, ContractDeletion, Page, PutRevision, RevisionWrite, Seq,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use std::num::NonZeroU32;
use std::sync::Arc;

use crate::sharded_races_test::{Gated, gated};
use crate::state::test_support::create;

const HOME: u16 = 0;
const APART: u16 = 2;

fn orders() -> ContractPackage {
    "acme.orders.v1".parse().unwrap()
}

fn the_ops() -> BTreeSet<OpId> {
    BTreeSet::from([create()])
}

fn seq(number: u64) -> Seq {
    Seq::from(number)
}

async fn a_pushed_contract() -> Arc<Gated> {
    let rig = gated();
    rig.router
        .put_revision(
            RevisionWrite {
                package: orders(),
                content_hash: format!("sha256:{:1<64}", "").parse().unwrap(),
                descriptor_set: Bytes::from_static(b"one"),
                pushed_by: "admin".to_owned(),
                forced: false,
                change_summary: String::new(),
            },
            seq(0),
        )
        .await
        .unwrap();
    rig
}

fn deleting(rig: &Arc<Gated>) -> tokio::task::JoinHandle<ostrel_backend::Result<ContractDeletion>> {
    let rig = Arc::clone(rig);
    tokio::spawn(async move {
        rig.router
            .delete_contract(&orders(), seq(1), &the_ops())
            .await
    })
}

async fn calls_of_the_op(rig: &Gated) -> usize {
    let filter = CallFilter {
        op: Some(create()),
        ..CallFilter::default()
    };
    rig.router
        .calls(
            filter,
            Page {
                after: None,
                limit: NonZeroU32::new(100).unwrap(),
            },
        )
        .await
        .unwrap()
        .items
        .len()
}

#[tokio::test]
async fn a_call_admitted_on_another_shard_while_the_deletion_waits_to_write_is_refused() {
    let rig = a_pushed_contract().await;
    let at_the_write = rig.shard(HOME).faults().hold_contract_deletions();
    let deletion = deleting(&rig);
    at_the_write.until_calls(1).await;

    let late = rig.router.admit(rig.call_in(APART, Vec::new())).await;
    at_the_write.release();
    let deleted = deletion.await.unwrap().unwrap();

    assert!(
        matches!(late, Err(BackendError::Conflict { .. })),
        "the call outlived the contract it was admitted under: {late:?}"
    );
    assert!(matches!(
        deleted,
        ContractDeletion::Decided(PutRevision::Written { .. })
    ));
    assert_eq!(calls_of_the_op(&rig).await, 0);
}

#[tokio::test]
async fn a_deletion_that_found_a_call_in_use_leaves_the_op_open_to_admission() {
    let rig = a_pushed_contract().await;
    let first = rig
        .router
        .admit(rig.call_in(APART, Vec::new()))
        .await
        .unwrap();
    assert!(matches!(first, Admission::Admitted { .. }));

    let refused = rig
        .router
        .delete_contract(&orders(), seq(1), &the_ops())
        .await
        .unwrap();
    let after = rig.router.admit(rig.call_in(1, Vec::new())).await.unwrap();

    assert_eq!(refused, ContractDeletion::InUse { ops: the_ops() });
    assert!(matches!(after, Admission::Admitted { .. }), "{after:?}");
}

#[tokio::test]
async fn a_shard_that_cannot_be_asked_refuses_the_deletion_and_leaves_every_op_open() {
    let rig = a_pushed_contract().await;
    rig.shard(3).faults().make_unavailable(1);

    let refused = rig
        .router
        .delete_contract(&orders(), seq(1), &the_ops())
        .await;
    let after = rig.router.admit(rig.call_in(1, Vec::new())).await.unwrap();

    assert!(
        matches!(refused, Err(BackendError::NotExecuted { .. })),
        "{refused:?}"
    );
    assert_eq!(
        rig.router.revisions(&orders()).await.unwrap().len(),
        1,
        "nothing was deleted"
    );
    assert!(matches!(after, Admission::Admitted { .. }), "{after:?}");
}
