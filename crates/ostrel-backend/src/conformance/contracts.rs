use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::{NodeId, Ts};

use super::events::next_event;
use super::samples::{
    LEASE_TTL, group, new_call, op, package, registration, rev, revision_write, seq, session,
};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    CallSelector, CancelRequest, Channel, ContractChange, ContractChanges, ContractDeletion, Event,
    OpClosureRefusal, PutRevision, Revision, RevisionMeta, RevisionNumber, RevisionWrite, Seq,
};
use crate::{Backend, BackendError};

/// What a Backend stores for `write` once it is revision `revision`, pushed at `pushed_at`.
fn stored(write: &RevisionWrite, revision: RevisionNumber, pushed_at: Ts) -> Revision {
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

/// A deletion of `package` expecting `expect_seq` that checks no op's use, as a caller with no ops to check does.
async fn delete_unchecked<B: Backend>(
    backend: &B,
    package: &ContractPackage,
    expect_seq: Seq,
) -> Result<PutRevision, ConformanceError> {
    match backend
        .delete_contract(package, expect_seq, &BTreeSet::new())
        .await?
    {
        ContractDeletion::Decided(put) => Ok(put),
        ContractDeletion::InUse { .. } => Err(ConformanceError::Setup {
            what: "a deletion that names no op was refused as in use",
        }),
        ContractDeletion::TooManyOps { .. } => Err(ConformanceError::Setup {
            what: "a deletion that names no op was refused as naming too many",
        }),
    }
}

pub async fn f2_put_revision_first_write_is_revision_1_at_seq_1<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    let first = revision_write(&orders, "orders-1");

    let written = backend.put_revision(first.clone(), seq(0)).await?;

    assert_eq!(
        written,
        PutRevision::Written {
            seq: seq(1),
            revision: rev(1)
        },
        "the first write is revision 1 at seq 1"
    );
    let expected = stored(&first, rev(1), conformance_start());
    assert_eq!(
        backend.revision(&orders, rev(1)).await?,
        Some(expected.clone()),
        "the revision is stored with its push metadata at backend time"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![expected.meta],
        "the history holds the first revision"
    );
    assert_eq!(
        backend.revision(&orders, rev(2)).await?,
        None,
        "no revision 2 was written"
    );
    let billing = package("acme.billing.v1");
    assert_eq!(
        backend.revision(&billing, rev(1)).await?,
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
    backend.put_revision(first.clone(), seq(0)).await?;
    fixture.clock().advance(Duration::from_secs(1))?;
    let same_content = RevisionWrite {
        pushed_by: "someone-else".to_owned(),
        change_summary: "pushed again".to_owned(),
        ..first.clone()
    };

    let at_current_seq = backend.put_revision(same_content.clone(), seq(1)).await?;
    let at_stale_seq = backend.put_revision(same_content, seq(0)).await?;

    assert_eq!(
        at_current_seq,
        PutRevision::Unchanged { revision: rev(1) },
        "the latest content again writes nothing"
    );
    assert_eq!(
        at_stale_seq,
        PutRevision::Unchanged { revision: rev(1) },
        "a replayed push is unchanged even though the sequence moved on"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![stored(&first, rev(1), conformance_start()).meta],
        "the stored revision keeps its original push metadata"
    );
    assert_eq!(
        backend.contracts(seq(0)).await?.seq,
        seq(1),
        "an unchanged push does not advance the sequence"
    );

    backend
        .put_revision(revision_write(&orders, "orders-2"), seq(1))
        .await?;
    let older_content_again = backend
        .put_revision(revision_write(&orders, "orders-1"), seq(2))
        .await?;

    assert_eq!(
        older_content_again,
        PutRevision::Written {
            seq: seq(3),
            revision: rev(3)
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
    backend.put_revision(first.clone(), seq(0)).await?;

    let behind = backend
        .put_revision(revision_write(&orders, "orders-2"), seq(0))
        .await?;
    let ahead = backend
        .put_revision(revision_write(&orders, "orders-2"), seq(2))
        .await?;
    let other_contract = backend
        .put_revision(revision_write(&billing, "billing-1"), seq(0))
        .await?;

    let mismatch = PutRevision::SeqMismatch { current: seq(1) };
    assert_eq!(behind, mismatch, "an older sequence is a mismatch");
    assert_eq!(ahead, mismatch, "a newer sequence is a mismatch");
    assert_eq!(
        other_contract, mismatch,
        "the sequence is global across contracts"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![stored(&first, rev(1), conformance_start()).meta],
        "a mismatched push writes nothing"
    );
    assert_eq!(
        backend.revisions(&billing).await?,
        Vec::new(),
        "a mismatched push creates no contract"
    );
    assert_eq!(
        backend.contracts(seq(0)).await?.seq,
        seq(1),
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
        backend.contracts(seq(0)).await?,
        ContractChanges {
            seq: seq(0),
            changes: Vec::new()
        },
        "a new Backend has no contracts at seq 0"
    );

    backend
        .put_revision(revision_write(&orders, "orders-1"), seq(0))
        .await?;
    let billing_1 = revision_write(&billing, "billing-1");
    backend.put_revision(billing_1.clone(), seq(1)).await?;
    let orders_2 = revision_write(&orders, "orders-2");
    backend.put_revision(orders_2.clone(), seq(2)).await?;
    let latest_billing = ContractChange::Latest(stored(&billing_1, rev(1), conformance_start()));
    let latest_orders = ContractChange::Latest(stored(&orders_2, rev(2), conformance_start()));

    let everything = ContractChanges {
        seq: seq(3),
        changes: vec![latest_billing.clone(), latest_orders.clone()],
    };
    assert_eq!(
        backend.contracts(seq(0)).await?,
        everything,
        "every contract's latest revision, in the order of their last change"
    );
    assert_eq!(
        backend.contracts(seq(1)).await?,
        everything,
        "a contract whose latest change is newer is listed once with its latest revision"
    );
    assert_eq!(
        backend.contracts(seq(2)).await?,
        ContractChanges {
            seq: seq(3),
            changes: vec![latest_orders]
        },
        "only contracts changed after the given sequence"
    );
    assert_eq!(
        backend.contracts(seq(3)).await?,
        ContractChanges {
            seq: seq(3),
            changes: Vec::new()
        },
        "nothing changed after the current sequence"
    );
    assert_eq!(
        backend.contracts(seq(4)).await?,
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
        .put_revision(revision_write(&orders, "orders-1"), seq(0))
        .await?;
    backend
        .put_revision(revision_write(&orders, "orders-2"), seq(1))
        .await?;
    let billing_1 = revision_write(&billing, "billing-1");
    backend.put_revision(billing_1.clone(), seq(2)).await?;

    let deleted = delete_unchecked(backend, &orders, seq(3)).await?;

    assert_eq!(
        deleted,
        PutRevision::Written {
            seq: seq(4),
            revision: rev(2)
        },
        "a deletion advances the sequence and names the revision that was latest"
    );
    assert_eq!(
        backend.revision(&orders, rev(1)).await?,
        None,
        "revision 1 is gone"
    );
    assert_eq!(
        backend.revision(&orders, rev(2)).await?,
        None,
        "revision 2 is gone"
    );
    assert_eq!(
        backend.revisions(&orders).await?,
        Vec::new(),
        "a deleted contract has no history"
    );
    assert_eq!(
        backend.contracts(seq(3)).await?,
        ContractChanges {
            seq: seq(4),
            changes: vec![ContractChange::Deleted(orders.clone())]
        },
        "the deletion is a change"
    );
    assert_eq!(
        backend.contracts(seq(0)).await?,
        ContractChanges {
            seq: seq(4),
            changes: vec![
                ContractChange::Latest(stored(&billing_1, rev(1), conformance_start())),
                ContractChange::Deleted(orders),
            ]
        },
        "a deleted contract is listed as deleted"
    );

    let stale = delete_unchecked(backend, &billing, seq(3)).await?;

    assert_eq!(
        stale,
        PutRevision::SeqMismatch { current: seq(4) },
        "a deletion at a stale sequence is a mismatch"
    );
    assert_eq!(
        backend.revisions(&billing).await?.len(),
        1,
        "a mismatched deletion deletes nothing"
    );
    Ok(())
}

/// The ops the contract `acme.orders.v1` has over its revisions: `Create` of every revision, `Ship` of the first
/// only. A deletion names all of them.
fn orders_ops() -> (OpId, OpId, BTreeSet<OpId>) {
    let create = op("acme.orders.v1.Orders/Create");
    let ship = op("acme.orders.v1.Orders/Ship");
    let all = BTreeSet::from([create.clone(), ship.clone()]);
    (create, ship, all)
}

/// A contract of two revisions at sequence 2.
async fn two_revisions<B: Backend>(
    backend: &B,
    orders: &ContractPackage,
) -> Result<(), ConformanceError> {
    backend
        .put_revision(revision_write(orders, "orders-1"), seq(0))
        .await?;
    backend
        .put_revision(revision_write(orders, "orders-2"), seq(1))
        .await?;
    Ok(())
}

/// Whether the contract is still stored whole at sequence 2.
async fn is_untouched<B: Backend>(
    backend: &B,
    orders: &ContractPackage,
) -> Result<bool, ConformanceError> {
    Ok(backend.revisions(orders).await?.len() == 2
        && backend.contracts(seq(0)).await?.seq == seq(2))
}

pub async fn f412_a_contract_whose_op_has_a_live_registration_is_not_deleted_and_the_ops_in_use_are_named<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    two_revisions(backend, &orders).await?;
    let (create, ship, all) = orders_ops();
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &group("default"),
        std::slice::from_ref(&ship),
    );
    backend.register(responder.clone()).await?;

    let refused = backend.delete_contract(&orders, seq(2), &all).await?;

    assert_eq!(
        refused,
        ContractDeletion::InUse {
            ops: BTreeSet::from([ship.clone()])
        },
        "Ship, an op of the first revision only, is served: the deletion names it and not Create"
    );
    assert!(
        is_untouched(backend, &orders).await?,
        "a refused deletion deletes nothing and does not move the sequence"
    );
    assert_eq!(
        backend
            .delete_contract(&orders, seq(2), &BTreeSet::from([create.clone()]))
            .await?,
        ContractDeletion::Decided(PutRevision::Written {
            seq: seq(3),
            revision: rev(2)
        }),
        "an op the caller does not name is not looked at, so the deletion that names only Create is written"
    );
    Ok(())
}

pub async fn f413_a_contract_whose_op_has_a_call_that_is_not_terminal_is_not_deleted_until_the_call_ends<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    two_revisions(backend, &orders).await?;
    let (create, _ship, all) = orders_ops();
    let call = new_call(&create, backend.now().await?);
    backend.admit(call.clone()).await?;

    let refused = backend.delete_contract(&orders, seq(2), &all).await?;

    assert_eq!(
        refused,
        ContractDeletion::InUse {
            ops: BTreeSet::from([create.clone()])
        },
        "an admitted call is a use of its op"
    );
    assert!(
        is_untouched(backend, &orders).await?,
        "a refused deletion deletes nothing and does not move the sequence"
    );

    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await?;

    assert_eq!(
        backend.delete_contract(&orders, seq(2), &all).await?,
        ContractDeletion::Decided(PutRevision::Written {
            seq: seq(3),
            revision: rev(2)
        }),
        "a call that ended is no use, whatever it keeps of its result"
    );
    Ok(())
}

pub async fn f414_a_registration_that_was_deregistered_or_whose_lease_ended_is_no_use_and_the_use_is_read_at_the_deletion<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    two_revisions(backend, &orders).await?;
    let (create, ship, all) = orders_ops();
    let node_id = NodeId::generate();
    let leaving = registration(
        &session("s1"),
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let lapsing = registration(
        &session("s2"),
        node_id,
        &group("default"),
        std::slice::from_ref(&ship),
    );
    backend.register(leaving.clone()).await?;
    backend.register(lapsing).await?;
    assert_eq!(
        backend.delete_contract(&orders, seq(2), &all).await?,
        ContractDeletion::InUse { ops: all.clone() },
        "both ops are served"
    );

    backend.deregister(&leaving.reg_id).await?;
    assert_eq!(
        backend.delete_contract(&orders, seq(2), &all).await?,
        ContractDeletion::InUse {
            ops: BTreeSet::from([ship])
        },
        "a deregistration is seen by the next deletion"
    );
    fixture.clock().advance(LEASE_TTL)?;

    assert_eq!(
        backend.delete_contract(&orders, seq(2), &all).await?,
        ContractDeletion::Decided(PutRevision::Written {
            seq: seq(3),
            revision: rev(2)
        }),
        "a registration whose lease has ended is no use, swept or not"
    );
    Ok(())
}

pub async fn f415_a_stale_sequence_a_deleted_contract_or_an_unknown_one_is_answered_before_use_is_looked_at<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    two_revisions(backend, &orders).await?;
    let (create, _ship, all) = orders_ops();
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(responder.clone()).await?;

    assert_eq!(
        backend.delete_contract(&orders, seq(1), &all).await?,
        ContractDeletion::Decided(PutRevision::SeqMismatch { current: seq(2) }),
        "the ops the caller read are those of another sequence: it reads them again before use matters"
    );
    assert!(
        matches!(
            backend
                .delete_contract(&package("acme.billing.v1"), seq(2), &all)
                .await,
            Err(BackendError::Invalid { .. })
        ),
        "an unknown contract is invalid, whatever its ops' use"
    );

    backend.deregister(&responder.reg_id).await?;
    backend.delete_contract(&orders, seq(2), &all).await?;
    backend.register(responder).await?;
    assert_eq!(
        backend.delete_contract(&orders, seq(3), &all).await?,
        ContractDeletion::Decided(PutRevision::Unchanged { revision: rev(2) }),
        "a contract that was deleted stays deleted, and an op that is served is no refusal of that"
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
    backend.put_revision(orders_1.clone(), seq(0)).await?;
    let second_push = fixture.clock().advance(Duration::from_secs(1))?;
    backend.put_revision(orders_2.clone(), seq(1)).await?;
    backend
        .put_revision(revision_write(&billing, "billing-1"), seq(2))
        .await?;
    let third_push = fixture.clock().advance(Duration::from_secs(1))?;
    backend.put_revision(orders_3.clone(), seq(3)).await?;

    let history = backend.revisions(&orders).await?;

    assert_eq!(
        history,
        vec![
            stored(&orders_1, rev(1), conformance_start()).meta,
            stored(&orders_2, rev(2), second_push).meta,
            stored(&orders_3, rev(3), third_push).meta,
        ],
        "one entry per revision, oldest first, each pushed at its own backend time"
    );
    assert_eq!(
        backend.revision(&orders, rev(2)).await?,
        Some(stored(&orders_2, rev(2), second_push)),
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
        backend.put_revision(revision_write(&orders, "orders-a"), seq(0)),
        backend.put_revision(revision_write(&orders, "orders-b"), seq(0)),
        backend.put_revision(revision_write(&orders, "orders-c"), seq(0)),
        backend.put_revision(revision_write(&billing, "billing-a"), seq(0)),
        backend.put_revision(revision_write(&billing, "billing-b"), seq(0)),
        backend.put_revision(revision_write(&billing, "billing-c"), seq(0)),
    );
    let results = [
        pushes.0?, pushes.1?, pushes.2?, pushes.3?, pushes.4?, pushes.5?,
    ];

    let written = results
        .iter()
        .filter(|result| {
            **result
                == PutRevision::Written {
                    seq: seq(1),
                    revision: rev(1),
                }
        })
        .count();
    let mismatched = results
        .iter()
        .filter(|result| **result == PutRevision::SeqMismatch { current: seq(1) })
        .count();
    assert_eq!(written, 1, "exactly one push wins seq 1: {results:?}");
    assert_eq!(
        mismatched, 5,
        "every other push sees the winner's sequence: {results:?}"
    );
    let changes = backend.contracts(seq(0)).await?;
    assert_eq!(changes.seq, seq(1), "one write advanced the sequence once");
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
        .put_revision(revision_write(&orders, "orders-1"), seq(0))
        .await?;
    delete_unchecked(backend, &orders, seq(1)).await?;

    let again = delete_unchecked(backend, &orders, seq(2)).await?;
    let replayed = delete_unchecked(backend, &orders, seq(1)).await?;
    let unknown = backend
        .delete_contract(&package("acme.billing.v1"), seq(2), &BTreeSet::new())
        .await;

    assert_eq!(
        again,
        PutRevision::Unchanged { revision: rev(1) },
        "a deleted contract stays deleted without a new change"
    );
    assert_eq!(
        replayed,
        PutRevision::Unchanged { revision: rev(1) },
        "a replayed deletion is unchanged even though the sequence moved on"
    );
    assert!(
        matches!(unknown, Err(BackendError::Invalid { .. })),
        "a contract that never had a revision cannot be deleted: {unknown:?}"
    );
    assert_eq!(
        backend.contracts(seq(0)).await?.seq,
        seq(2),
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
    backend.put_revision(orders_1.clone(), seq(0)).await?;
    delete_unchecked(backend, &orders, seq(1)).await?;

    let pushed_again = backend.put_revision(orders_1.clone(), seq(2)).await?;

    assert_eq!(
        pushed_again,
        PutRevision::Written {
            seq: seq(3),
            revision: rev(2)
        },
        "the deleted revision's content is new again, under a revision number never used before"
    );
    let revision_2 = stored(&orders_1, rev(2), conformance_start());
    assert_eq!(
        backend.revisions(&orders).await?,
        vec![revision_2.meta.clone()],
        "the deleted revisions stay gone"
    );
    assert_eq!(
        backend.contracts(seq(2)).await?,
        ContractChanges {
            seq: seq(3),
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
        .put_revision(revision_write(&orders, "orders-1"), seq(0))
        .await?;
    let written = next_event(&mut events).await?;
    backend
        .put_revision(revision_write(&orders, "orders-1"), seq(1))
        .await?;
    backend
        .put_revision(revision_write(&orders, "orders-2"), seq(0))
        .await?;
    delete_unchecked(backend, &orders, seq(1)).await?;
    let deleted = next_event(&mut events).await?;

    assert_eq!(
        written,
        Event::ContractsChanged { seq: seq(1) },
        "a written revision is published with its sequence"
    );
    assert_eq!(
        deleted,
        Event::ContractsChanged { seq: seq(2) },
        "a deletion is published with its sequence, and unchanged or mismatched pushes publish nothing"
    );
    Ok(())
}

/// What one round of [`f421_a_deletion_and_a_use_that_run_together_leave_one_of_the_two_consistent_outcomes`]
/// races: the deletion of a contract against a registration of its op, or against the admission of a call of it.
#[derive(Clone, Copy, Debug)]
enum Rival {
    Registration,
    Call,
}

/// Whether the call rival was refused for the closure of its op, which is an outcome of the race: the call was not
/// written. Any other failure of the rival is the test's.
fn refused_for_the_closure(
    rival: Rival,
    done: Result<(), BackendError>,
) -> Result<bool, BackendError> {
    match done {
        Ok(()) => Ok(false),
        Err(error)
            if matches!(rival, Rival::Call)
                && matches!(
                    OpClosureRefusal::of(&error),
                    Some(OpClosureRefusal::Closed { .. })
                ) =>
        {
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

/// A consistency check, not a proof that the deletion is atomic: the two run together and whichever order they took
/// leaves one of two outcomes. That the check and the write are one step is structural (one script on Redis, one lock
/// on memory) and F412 to F414 pin what the check sees.
pub async fn f421_a_deletion_and_a_use_that_run_together_leave_one_of_the_two_consistent_outcomes<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const ROUNDS: usize = 24;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    for round in 0..ROUNDS {
        let rival = if round % 2 == 0 {
            Rival::Registration
        } else {
            Rival::Call
        };
        let orders = package(&format!("acme.race{round}.v1"));
        let before = backend.contracts(seq(0)).await?.seq;
        backend
            .put_revision(revision_write(&orders, "orders-1"), before)
            .await?;
        let after_the_push = backend.contracts(seq(0)).await?.seq;
        let served = op(&format!("acme.race{round}.v1.Orders/Create"));
        let ops = BTreeSet::from([served.clone()]);
        let responder = registration(
            &session(&format!("race-{round}")),
            NodeId::generate(),
            &group("default"),
            std::slice::from_ref(&served),
        );
        let call = new_call(&served, backend.now().await?);

        let (deletion, rival_done) = tokio::join!(
            backend.delete_contract(&orders, after_the_push, &ops),
            async {
                match rival {
                    Rival::Registration => backend.register(responder.clone()).await.map(drop),
                    Rival::Call => backend.admit(call.clone()).await.map(drop),
                }
            }
        );
        let refused_while_closed = refused_for_the_closure(rival, rival_done)?;

        match deletion? {
            ContractDeletion::InUse { ops: named } => {
                assert!(
                    !refused_while_closed,
                    "round {round} ({rival:?}): a call refused for the closure of its op was not written, so the deletion cannot have seen it"
                );
                assert_eq!(
                    named, ops,
                    "round {round} ({rival:?}): a deletion that saw the use names the op"
                );
                assert_eq!(
                    backend.revisions(&orders).await?.len(),
                    1,
                    "round {round} ({rival:?}): a refused deletion deleted nothing"
                );
                match rival {
                    Rival::Registration => {
                        backend.deregister(&responder.reg_id).await?;
                    }
                    Rival::Call => {
                        backend
                            .cancel(
                                CallSelector::CallId(call.call_id),
                                CancelRequest {
                                    reason: "race over".to_owned(),
                                    by: "client-a".to_owned(),
                                },
                            )
                            .await?;
                    }
                }
                assert!(
                    matches!(
                        backend
                            .delete_contract(&orders, after_the_push, &ops)
                            .await?,
                        ContractDeletion::Decided(PutRevision::Written { .. })
                    ),
                    "round {round} ({rival:?}): once the use ended the deletion is written"
                );
            }
            ContractDeletion::Decided(PutRevision::Written { .. }) => {
                assert!(
                    backend.revisions(&orders).await?.is_empty(),
                    "round {round} ({rival:?}): a deletion that did not see the use deleted the contract whole, and the use came after it"
                );
                if refused_while_closed {
                    assert_eq!(
                        backend.call(&call.call_id).await?,
                        None,
                        "round {round} ({rival:?}): a call refused for the closure of its op was not written"
                    );
                }
            }
            ContractDeletion::Decided(_) | ContractDeletion::TooManyOps { .. } => {
                return Err(ConformanceError::Setup {
                    what: "the deletion of a contract at its sequence is decided by a use that is neither written nor refused",
                });
            }
        }
    }
    Ok(())
}

pub async fn f425_a_deletion_removes_the_index_entries_of_calls_that_are_gone_as_it_reads_them<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let orders = package("acme.orders.v1");
    two_revisions(backend, &orders).await?;
    let (create, _ship, all) = orders_ops();
    for _ in 0..3 {
        let call = new_call(&create, backend.now().await?);
        backend.admit(call.clone()).await?;
        factory
            .lose_call(backend.inner(), &call.call_id)
            .await
            .map_err(|source| ConformanceError::Factory { source })?;
    }

    assert_eq!(
        backend.delete_contract(&orders, seq(2), &all).await?,
        ContractDeletion::Decided(PutRevision::Written {
            seq: seq(3),
            revision: rev(2)
        }),
        "calls that are gone are no use of their op"
    );

    assert_eq!(
        backend.cluster_counts().await?.calls_in_flight.get(&create),
        None,
        "the deletion that read the calls that are gone removed them from the calls in flight of the op"
    );
    Ok(())
}
