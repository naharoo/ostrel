//! The steps of a contract deletion that spans shards, each held open at the write while a call of the contract's
//! op is admitted, or a shard cannot be asked.

use std::collections::BTreeSet;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::types::{
    Admission, CallFilter, ContractDeletion, Page, PutRevision, RevisionWrite, Seq,
};
use ostrel_backend::types::{ClosureOwner, OpClosureRefusal};
use ostrel_backend::{
    Backend, BackendError, ManualClock, ShardCount, ShardableBackend, ShardedBackend, SlotMap,
};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::NodeId;
use std::num::NonZeroU32;
use std::sync::Arc;

use crate::MemoryBackend;
use crate::sharded_races_test::{Gated, gated, keyed};
use crate::state::test_support::{create, ts};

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
    pushed_on(gated()).await
}

/// A rig whose shards each read a clock of their own, so that a lease lapses on one shard and not on another.
fn shards_on_clocks_of_their_own() -> (Arc<Gated>, Vec<Arc<ManualClock>>) {
    let clocks: Vec<Arc<ManualClock>> = (0..4)
        .map(|_| Arc::new(ManualClock::new(ts(1_000))))
        .collect();
    let map = SlotMap::new(ShardCount::new(4).unwrap());
    let shards = clocks
        .iter()
        .map(|clock| FaultyBackend::new(MemoryBackend::new(Arc::<ManualClock>::clone(clock))))
        .collect();
    let rig = Arc::new(Gated {
        router: ShardedBackend::new(map, shards).unwrap(),
        clock: Arc::clone(&clocks[0]),
        map,
    });
    (rig, clocks)
}

const LONG_PAST_ANY_LEASE: Duration = Duration::from_secs(600);

fn lapse(clock: &ManualClock) {
    clock.advance(LONG_PAST_ANY_LEASE).unwrap();
}

async fn pushed_on(rig: Arc<Gated>) -> Arc<Gated> {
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
        matches!(&late, Err(error) if error.proves_not_executed() && error.is_retryable()
            && matches!(OpClosureRefusal::of(error), Some(OpClosureRefusal::Closed { .. }))),
        "a call refused for the deletion of its contract was not written, and says so: {late:?}"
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

async fn a_deletion_held_at_its_write(
    rig: &Arc<Gated>,
) -> (
    Arc<ostrel_backend::conformance::Hold>,
    tokio::task::JoinHandle<ostrel_backend::Result<ContractDeletion>>,
) {
    let at_the_write = rig.shard(HOME).faults().hold_contract_deletions();
    let deletion = deleting(rig);
    at_the_write.until_calls(1).await;
    (at_the_write, deletion)
}

fn written(deleted: &ostrel_backend::Result<ContractDeletion>) -> bool {
    matches!(
        deleted,
        Ok(ContractDeletion::Decided(PutRevision::Written { .. }))
    )
}

#[tokio::test]
async fn a_closure_that_lapses_on_another_shard_before_the_home_write_does_not_leave_a_call_of_the_deleted_contract()
 {
    let (rig, clocks) = shards_on_clocks_of_their_own();
    let rig = pushed_on(rig).await;
    let (at_the_write, deletion) = a_deletion_held_at_its_write(&rig).await;

    lapse(&clocks[usize::from(APART)]);
    let late = rig.router.admit(rig.call_in(APART, Vec::new())).await;
    at_the_write.release();
    let deleted = deletion.await.unwrap();

    assert!(
        !(matches!(late, Ok(Admission::Admitted { .. })) && written(&deleted)),
        "the call outlived the contract: admitted {late:?}, deletion {deleted:?}"
    );
}

#[tokio::test]
async fn a_closure_that_lapsed_on_the_home_shard_refuses_the_deletion_at_its_write() {
    let (rig, clocks) = shards_on_clocks_of_their_own();
    let rig = pushed_on(rig).await;
    let (at_the_write, deletion) = a_deletion_held_at_its_write(&rig).await;

    lapse(&clocks[usize::from(HOME)]);
    at_the_write.release();
    let deleted = deletion.await.unwrap();

    assert!(
        matches!(&deleted, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "{deleted:?}"
    );
    assert_eq!(rig.router.revisions(&orders()).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_reopen_that_was_lost_leaves_no_way_to_admit_a_call_of_the_deleted_contract_once_its_lease_lapsed()
 {
    let (rig, clocks) = shards_on_clocks_of_their_own();
    let rig = pushed_on(rig).await;
    let (at_the_write, deletion) = a_deletion_held_at_its_write(&rig).await;

    rig.shard(3).faults().make_unavailable(1);
    at_the_write.release();
    let deleted = deletion.await.unwrap();
    lapse(&clocks[3]);
    let late = rig.router.admit(rig.call_in(3, Vec::new())).await;

    assert!(written(&deleted), "{deleted:?}");
    assert!(
        matches!(&late, Err(error) if error.proves_not_executed()),
        "a call of a deleted contract was admitted through a closure nobody reopened: {late:?}"
    );
}

#[tokio::test]
async fn a_closure_whose_deleter_died_is_reopened_by_the_first_admission_that_finds_it_lapsed() {
    let (rig, clocks) = shards_on_clocks_of_their_own();
    let rig = pushed_on(rig).await;
    let dead = ClosureOwner::of_deletion(&NodeId::generate());
    for index in 0..4 {
        rig.shard(index)
            .close_ops(&dead, &the_ops(), Duration::from_secs(30))
            .await
            .unwrap();
    }
    lapse(&clocks[usize::from(APART)]);

    let first = rig.router.admit(rig.call_in(APART, Vec::new())).await;
    let second = rig.router.admit(rig.call_in(APART, Vec::new())).await;

    assert!(matches!(first, Ok(Admission::Admitted { .. })), "{first:?}");
    assert!(
        matches!(second, Ok(Admission::Admitted { .. })),
        "{second:?}"
    );
}

#[tokio::test]
async fn a_closure_that_lapses_on_a_shard_during_the_scan_refuses_the_deletion() {
    let (rig, clocks) = shards_on_clocks_of_their_own();
    let rig = pushed_on(rig).await;
    let on_its_last_shard = rig.shard(3).faults().hold_calls();
    let deletion = deleting(&rig);
    on_its_last_shard.until_calls(1).await;

    lapse(&clocks[1]);
    on_its_last_shard.release();
    let deleted = deletion.await.unwrap();

    assert!(
        matches!(&deleted, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "{deleted:?}"
    );
    assert_eq!(rig.router.revisions(&orders()).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_closure_of_a_rival_deletion_refuses_the_deletion_as_not_executed_and_is_left_as_it_was()
{
    let rig = a_pushed_contract().await;
    let rival = ClosureOwner::of_deletion(&NodeId::generate());
    rig.shard(APART)
        .close_ops(&rival, &the_ops(), Duration::from_secs(30))
        .await
        .unwrap();

    let refused = rig
        .router
        .delete_contract(&orders(), seq(1), &the_ops())
        .await;
    let held = rig.shard(APART).ops_closed_for(&rival, &the_ops()).await;

    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "{refused:?}"
    );
    assert!(held.unwrap(), "the rival's closure was taken over");
}

#[tokio::test]
async fn a_call_that_attached_to_a_key_and_is_sent_again_is_answered_as_before_while_its_op_is_closed()
 {
    let rig = a_pushed_contract().await;
    let key_shard = rig.map.shard_of(keyed(7, Vec::new()).call_id.slot());
    rig.router.admit(keyed(7, Vec::new())).await.unwrap();
    let attaching = keyed(7, Vec::new());
    let attached = rig.router.admit(attaching.clone()).await.unwrap();
    let closer = ClosureOwner::of_deletion(&NodeId::generate());
    rig.shard(key_shard.get())
        .close_ops(&closer, &the_ops(), Duration::from_secs(30))
        .await
        .unwrap();

    let again = rig.router.admit(attaching).await;

    let (Admission::Attached { call_id, .. }, Admission::Attached { call_id: first, .. }) =
        (again.unwrap(), attached)
    else {
        panic!("a call sent again attaches to the holder of its key as before");
    };
    assert_eq!(call_id, first);
}

struct CountingClock {
    now: ManualClock,
    reads: std::sync::atomic::AtomicU32,
}

impl ostrel_backend::Clock for CountingClock {
    fn now(&self) -> ostrel_values::Ts {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.now.now()
    }

    fn sleep_until(&self, until: ostrel_values::Ts) -> ostrel_backend::Sleep<'_> {
        self.now.sleep_until(until)
    }
}

#[tokio::test]
async fn a_deletion_written_under_its_closure_checks_the_closure_and_writes_in_one_step_at_one_time()
 {
    let clock = Arc::new(CountingClock {
        now: ManualClock::new(ts(1_000)),
        reads: std::sync::atomic::AtomicU32::new(0),
    });
    let shard = MemoryBackend::new(Arc::<CountingClock>::clone(&clock));
    shard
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
    let owner = ClosureOwner::of_deletion(&NodeId::generate());
    shard
        .close_ops(&owner, &the_ops(), Duration::from_secs(30))
        .await
        .unwrap();
    let before = clock.reads.load(std::sync::atomic::Ordering::SeqCst);

    shard
        .delete_contract_closed(&owner, &orders(), seq(1), &the_ops())
        .await
        .unwrap();

    assert_eq!(
        clock.reads.load(std::sync::atomic::Ordering::SeqCst) - before,
        1,
        "the closure was checked at one time and the contract written at another, with the shard open to others between"
    );
}

#[tokio::test]
async fn a_deletion_of_more_ops_than_its_closures_are_bounded_for_names_the_limit_and_the_count() {
    let rig = a_pushed_contract().await;
    let many: BTreeSet<OpId> = (0..33)
        .map(|n| format!("acme.orders.v1.Orders/Op{n}").parse().unwrap())
        .collect();

    let refused = rig.router.delete_contract(&orders(), seq(1), &many).await;

    let detail = match refused {
        Err(BackendError::Invalid { detail }) => detail,
        other => panic!("{other:?}"),
    };
    assert!(detail.contains("33") && detail.contains("32"), "{detail}");
}

/// Four shards on one clock, whose router reads one call at a time in its look for the calls of an op.
async fn shards_that_look_at_one_call_at_a_time() -> Arc<Gated> {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    let map = SlotMap::new(ShardCount::new(4).unwrap());
    let shards = (0..4)
        .map(|_| FaultyBackend::new(MemoryBackend::new(Arc::<ManualClock>::clone(&clock))))
        .collect();
    let rig = Arc::new(Gated {
        router: ShardedBackend::new(map, shards)
            .unwrap()
            .with_look_page(std::num::NonZeroU32::MIN),
        clock,
        map,
    });
    pushed_on(rig).await
}

/// `count` calls of the op on a shard apart from the home, whose retention then passes: each is a member of the
/// shard's calls in flight that holds no call any more.
async fn calls_that_were_lost_on_a_shard(rig: &Gated, count: usize) {
    for _ in 0..count {
        rig.router
            .admit(rig.call_in(APART, Vec::new()))
            .await
            .unwrap();
    }
    rig.clock.advance(Duration::from_hours(24 * 365)).unwrap();
}

#[tokio::test]
async fn a_look_for_calls_that_needs_a_third_page_refuses_the_deletion_as_not_executed_and_leaves_the_op_open()
 {
    let rig = shards_that_look_at_one_call_at_a_time().await;
    calls_that_were_lost_on_a_shard(&rig, 3).await;

    let refused = rig
        .router
        .delete_contract(&orders(), seq(1), &the_ops())
        .await;

    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed() && error.is_retryable()),
        "{refused:?}"
    );
    let open = rig.router.admit(rig.call_in(APART, Vec::new())).await;
    assert!(matches!(open, Ok(_)), "{open:?}");
}

#[tokio::test]
async fn a_look_for_calls_that_is_done_in_two_pages_goes_on_to_the_deletion() {
    let rig = shards_that_look_at_one_call_at_a_time().await;
    calls_that_were_lost_on_a_shard(&rig, 2).await;

    let deleted = rig
        .router
        .delete_contract(&orders(), seq(1), &the_ops())
        .await;

    assert!(
        matches!(
            deleted,
            Ok(ContractDeletion::Decided(PutRevision::Written { .. }))
        ),
        "{deleted:?}"
    );
}
