use std::time::Duration;

use ostrel_proto::identifiers::Ts;

use super::events::next_event;
use super::samples::{package, revision_write};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    Channel, ContractChange, ContractChanges, Event, PutRevision, Revision, RevisionMeta,
    RevisionWrite,
};
use crate::{Backend, BackendError};

/// What a Backend stores for `write` once it is revision `revision`, pushed at `pushed_at`.
fn stored(write: &RevisionWrite, revision: u32, pushed_at: Ts) -> Revision {
    Revision {
        meta: RevisionMeta {
            package: write.package.clone(),
            revision,
            content_hash: write.content_hash.clone(),
            pushed_by: write.pushed_by.clone(),
            pushed_at,
            forced: write.forced,
            change_summary: write.change_summary.clone(),
        },
        descriptor_set: write.descriptor_set.clone(),
    }
}

pub async fn f2_put_revision_first_write_is_revision_1_at_seq_1<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let first = revision_write(&orders, "orders-1");

    let written = backend.put_revision(first.clone(), 0).await?;

    assert_eq!(
        written,
        PutRevision::Written {
            seq: 1,
            revision: 1
        },
        "the first write is revision 1 at seq 1"
    );
    let expected = stored(&first, 1, conformance_start());
    assert_eq!(
        backend.revision(&orders, 1).await?,
        Some(expected.clone()),
        "the revision is stored with its push metadata at backend time"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![expected.meta],
        "the history holds the first revision"
    );
    assert_eq!(
        backend.revision(&orders, 0).await?,
        None,
        "revisions start at 1"
    );
    assert_eq!(
        backend.revision(&orders, 2).await?,
        None,
        "no revision 2 was written"
    );
    let billing = package("acme.billing.v1");
    assert_eq!(
        backend.revision(&billing, 1).await?,
        None,
        "an unknown contract has no revision"
    );
    assert_eq!(
        backend.revisions(&billing).await?,
        Vec::new(),
        "an unknown contract has no history"
    );
    Ok(())
}

pub async fn f3_put_revision_with_the_latest_content_hash_is_unchanged<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let first = revision_write(&orders, "orders-1");
    backend.put_revision(first.clone(), 0).await?;
    fixture.clock().advance(Duration::from_secs(1))?;
    let same_content = RevisionWrite {
        pushed_by: "someone-else".to_owned(),
        change_summary: "pushed again".to_owned(),
        ..first.clone()
    };

    let at_current_seq = backend.put_revision(same_content.clone(), 1).await?;
    let at_stale_seq = backend.put_revision(same_content, 0).await?;

    assert_eq!(
        at_current_seq,
        PutRevision::Unchanged { revision: 1 },
        "the latest content again writes nothing"
    );
    assert_eq!(
        at_stale_seq,
        PutRevision::Unchanged { revision: 1 },
        "a replayed push is unchanged even though the sequence moved on"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![stored(&first, 1, conformance_start()).meta],
        "the stored revision keeps its original push metadata"
    );
    assert_eq!(
        backend.contracts(0).await?.seq,
        1,
        "an unchanged push does not advance the sequence"
    );

    backend
        .put_revision(revision_write(&orders, "orders-2"), 1)
        .await?;
    let older_content_again = backend
        .put_revision(revision_write(&orders, "orders-1"), 2)
        .await?;

    assert_eq!(
        older_content_again,
        PutRevision::Written {
            seq: 3,
            revision: 3
        },
        "only the latest revision's content hash makes a push unchanged"
    );
    Ok(())
}

pub async fn f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let billing = package("acme.billing.v1");
    let first = revision_write(&orders, "orders-1");
    backend.put_revision(first.clone(), 0).await?;

    let behind = backend
        .put_revision(revision_write(&orders, "orders-2"), 0)
        .await?;
    let ahead = backend
        .put_revision(revision_write(&orders, "orders-2"), 2)
        .await?;
    let other_contract = backend
        .put_revision(revision_write(&billing, "billing-1"), 0)
        .await?;

    let mismatch = PutRevision::SeqMismatch { current: 1 };
    assert_eq!(behind, mismatch, "an older sequence is a mismatch");
    assert_eq!(ahead, mismatch, "a newer sequence is a mismatch");
    assert_eq!(
        other_contract, mismatch,
        "the sequence is global across contracts"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![stored(&first, 1, conformance_start()).meta],
        "a mismatched push writes nothing"
    );
    assert_eq!(
        backend.revisions(&billing).await?,
        Vec::new(),
        "a mismatched push creates no contract"
    );
    assert_eq!(
        backend.contracts(0).await?.seq,
        1,
        "a mismatched push does not advance the sequence"
    );
    Ok(())
}

pub async fn f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let billing = package("acme.billing.v1");

    assert_eq!(
        backend.contracts(0).await?,
        ContractChanges {
            seq: 0,
            changes: Vec::new()
        },
        "a new Backend has no contracts at seq 0"
    );

    backend
        .put_revision(revision_write(&orders, "orders-1"), 0)
        .await?;
    let billing_1 = revision_write(&billing, "billing-1");
    backend.put_revision(billing_1.clone(), 1).await?;
    let orders_2 = revision_write(&orders, "orders-2");
    backend.put_revision(orders_2.clone(), 2).await?;
    let latest_billing = ContractChange::Latest(stored(&billing_1, 1, conformance_start()));
    let latest_orders = ContractChange::Latest(stored(&orders_2, 2, conformance_start()));

    let everything = ContractChanges {
        seq: 3,
        changes: vec![latest_billing.clone(), latest_orders.clone()],
    };
    assert_eq!(
        backend.contracts(0).await?,
        everything,
        "every contract's latest revision, in the order of their last change"
    );
    assert_eq!(
        backend.contracts(1).await?,
        everything,
        "a contract whose latest change is newer is listed once with its latest revision"
    );
    assert_eq!(
        backend.contracts(2).await?,
        ContractChanges {
            seq: 3,
            changes: vec![latest_orders]
        },
        "only contracts changed after the given sequence"
    );
    assert_eq!(
        backend.contracts(3).await?,
        ContractChanges {
            seq: 3,
            changes: Vec::new()
        },
        "nothing changed after the current sequence"
    );
    assert_eq!(
        backend.contracts(4).await?,
        everything,
        "a sequence ahead of the Backend's gets every contract, as the Backend lost changes the caller saw"
    );
    Ok(())
}

pub async fn f6_delete_contract_removes_its_revisions_and_reports_it_deleted<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let billing = package("acme.billing.v1");
    backend
        .put_revision(revision_write(&orders, "orders-1"), 0)
        .await?;
    backend
        .put_revision(revision_write(&orders, "orders-2"), 1)
        .await?;
    let billing_1 = revision_write(&billing, "billing-1");
    backend.put_revision(billing_1.clone(), 2).await?;

    let deleted = backend.delete_contract(&orders, 3).await?;

    assert_eq!(
        deleted,
        PutRevision::Written {
            seq: 4,
            revision: 2
        },
        "a deletion advances the sequence and names the revision that was latest"
    );
    assert_eq!(
        backend.revision(&orders, 1).await?,
        None,
        "revision 1 is gone"
    );
    assert_eq!(
        backend.revision(&orders, 2).await?,
        None,
        "revision 2 is gone"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        Vec::new(),
        "a deleted contract has no history"
    );
    assert_eq!(
        backend.contracts(3).await?,
        ContractChanges {
            seq: 4,
            changes: vec![ContractChange::Deleted(orders.clone())]
        },
        "the deletion is a change"
    );
    assert_eq!(
        backend.contracts(0).await?,
        ContractChanges {
            seq: 4,
            changes: vec![
                ContractChange::Latest(stored(&billing_1, 1, conformance_start())),
                ContractChange::Deleted(orders),
            ]
        },
        "a deleted contract is listed as deleted"
    );

    let stale = backend.delete_contract(&billing, 3).await?;

    assert_eq!(
        stale,
        PutRevision::SeqMismatch { current: 4 },
        "a deletion at a stale sequence is a mismatch"
    );
    assert_eq!(
        backend.revisions(&billing).await?.len(),
        1,
        "a mismatched deletion deletes nothing"
    );
    Ok(())
}

pub async fn f7_revisions_lists_a_contract_history_oldest_first<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let billing = package("acme.billing.v1");
    let orders_1 = revision_write(&orders, "orders-1");
    let orders_2 = revision_write(&orders, "orders-2");
    let orders_3 = revision_write(&orders, "orders-3");
    backend.put_revision(orders_1.clone(), 0).await?;
    let second_push = fixture.clock().advance(Duration::from_secs(1))?;
    backend.put_revision(orders_2.clone(), 1).await?;
    backend
        .put_revision(revision_write(&billing, "billing-1"), 2)
        .await?;
    let third_push = fixture.clock().advance(Duration::from_secs(1))?;
    backend.put_revision(orders_3.clone(), 3).await?;

    let history = backend.revisions(&orders).await?;

    assert_eq!(
        history,
        vec![
            stored(&orders_1, 1, conformance_start()).meta,
            stored(&orders_2, 2, second_push).meta,
            stored(&orders_3, 3, third_push).meta,
        ],
        "one entry per revision, oldest first, each pushed at its own backend time"
    );
    assert_eq!(
        backend.revision(&orders, 2).await?,
        Some(stored(&orders_2, 2, second_push)),
        "an older revision stays readable"
    );
    Ok(())
}

pub async fn f8_concurrent_pushes_at_the_same_seq_write_exactly_one<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let billing = package("acme.billing.v1");

    let pushes = tokio::join!(
        backend.put_revision(revision_write(&orders, "orders-a"), 0),
        backend.put_revision(revision_write(&orders, "orders-b"), 0),
        backend.put_revision(revision_write(&orders, "orders-c"), 0),
        backend.put_revision(revision_write(&billing, "billing-a"), 0),
        backend.put_revision(revision_write(&billing, "billing-b"), 0),
        backend.put_revision(revision_write(&billing, "billing-c"), 0),
    );
    let results = [
        pushes.0?, pushes.1?, pushes.2?, pushes.3?, pushes.4?, pushes.5?,
    ];

    let written = results
        .iter()
        .filter(|result| {
            **result
                == PutRevision::Written {
                    seq: 1,
                    revision: 1,
                }
        })
        .count();
    let mismatched = results
        .iter()
        .filter(|result| **result == PutRevision::SeqMismatch { current: 1 })
        .count();
    assert_eq!(written, 1, "exactly one push wins seq 1: {results:?}");
    assert_eq!(
        mismatched, 5,
        "every other push sees the winner's sequence: {results:?}"
    );
    let changes = backend.contracts(0).await?;
    assert_eq!(changes.seq, 1, "one write advanced the sequence once");
    assert_eq!(
        changes.changes.len(),
        1,
        "only the winner's contract exists"
    );
    Ok(())
}

pub async fn f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    backend
        .put_revision(revision_write(&orders, "orders-1"), 0)
        .await?;
    backend.delete_contract(&orders, 1).await?;

    let again = backend.delete_contract(&orders, 2).await?;
    let replayed = backend.delete_contract(&orders, 1).await?;
    let unknown = backend
        .delete_contract(&package("acme.billing.v1"), 2)
        .await;

    assert_eq!(
        again,
        PutRevision::Unchanged { revision: 1 },
        "a deleted contract stays deleted without a new change"
    );
    assert_eq!(
        replayed,
        PutRevision::Unchanged { revision: 1 },
        "a replayed deletion is unchanged even though the sequence moved on"
    );
    assert!(
        matches!(unknown, Err(BackendError::Invalid { .. })),
        "a contract that never had a revision cannot be deleted: {unknown:?}"
    );
    assert_eq!(
        backend.contracts(0).await?.seq,
        2,
        "neither advances the sequence"
    );
    Ok(())
}

pub async fn f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let orders_1 = revision_write(&orders, "orders-1");
    backend.put_revision(orders_1.clone(), 0).await?;
    backend.delete_contract(&orders, 1).await?;

    let pushed_again = backend.put_revision(orders_1.clone(), 2).await?;

    assert_eq!(
        pushed_again,
        PutRevision::Written {
            seq: 3,
            revision: 2
        },
        "the deleted revision's content is new again, under a revision number never used before"
    );
    let revision_2 = stored(&orders_1, 2, conformance_start());
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![revision_2.meta.clone()],
        "the deleted revisions stay gone"
    );
    assert_eq!(
        backend.contracts(2).await?,
        ContractChanges {
            seq: 3,
            changes: vec![ContractChange::Latest(revision_2)]
        },
        "the contract is live again"
    );
    Ok(())
}

pub async fn f111_contract_changes_are_published_on_the_contracts_channel<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let mut events = backend.subscribe(&[Channel::Contracts]).await?;

    backend
        .put_revision(revision_write(&orders, "orders-1"), 0)
        .await?;
    let written = next_event(&mut events).await?;
    backend
        .put_revision(revision_write(&orders, "orders-1"), 1)
        .await?;
    backend
        .put_revision(revision_write(&orders, "orders-2"), 0)
        .await?;
    backend.delete_contract(&orders, 1).await?;
    let deleted = next_event(&mut events).await?;

    assert_eq!(
        written,
        Event::ContractsChanged { seq: 1 },
        "a written revision is published with its sequence"
    );
    assert_eq!(
        deleted,
        Event::ContractsChanged { seq: 2 },
        "a deletion is published with its sequence, and unchanged or mismatched pushes publish nothing"
    );
    Ok(())
}
