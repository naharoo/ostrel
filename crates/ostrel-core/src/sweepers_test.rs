use std::future::Future;
use std::sync::Barrier;
use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_backend::types::{AttemptResult, Capabilities, SweepKind};
use ostrel_config::{ConfigDuration, HousekeepingConfig};
use ostrel_proto::identifiers::Ts;

use super::*;
use crate::jitter::IntervalJitter;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{CallFixture, CallSettings, config, local_clock};
use tokio::sync::oneshot;

/// The result retention of the fixtures' calls, after which their records are swept.
const RESULT_RETENTION: Duration = Duration::from_secs(3600);

fn housekeeping() -> HousekeepingConfig {
    config().housekeeping
}

/// A jitter that always answers the shortest wait, a fifth less than the interval.
fn shortest() -> IntervalJitter<'static> {
    IntervalJitter { below: &|_bound| 0 }
}

/// A jitter that always answers the longest wait, a fifth more than the interval.
fn longest() -> IntervalJitter<'static> {
    IntervalJitter {
        below: &|bound| bound.get() - 1,
    }
}

fn capabilities(native_expiry: bool) -> Capabilities {
    Capabilities {
        native_expiry,
        notifications: false,
        durable: false,
        multi_node: false,
        max_value_bytes: 1024,
    }
}

/// A call that completed and is past its retention, with the Backend that holds it.
async fn swept() -> CallFixture {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture
        .backend
        .complete(
            &fixture.attempt,
            AttemptResult::Ok {
                result: bytes::Bytes::from_static(b"done"),
            },
            ostrel_backend::types::Next::Final,
        )
        .await
        .expect("the responder's result is recorded");
    fixture
        .clock
        .advance(RESULT_RETENTION)
        .expect("the test clock stays in range");
    fixture.backend.take_calls();
    fixture
}

fn sweepers<'a>(
    backend: &'a FakeBackend,
    clock: &'a ManualClock,
    jitter: IntervalJitter<'a>,
) -> Sweepers<'a> {
    Sweepers::new(backend, clock, &housekeeping(), jitter)
}

#[test]
fn the_core_loop_sweeps_every_record_family_its_calls_leave_behind() {
    assert_eq!(
        SWEPT,
        [
            SweepKind::Calls,
            SweepKind::Results,
            SweepKind::Registrations,
            SweepKind::Nodes,
            SweepKind::Dedup,
            SweepKind::Quotas,
        ]
    );
    assert_eq!(
        SweepKind::ALL
            .into_iter()
            .filter(|kind| !SWEPT.contains(kind))
            .collect::<Vec<_>>(),
        vec![
            SweepKind::Streams,
            SweepKind::Revisions,
            SweepKind::Deks,
            SweepKind::Audit,
        ],
        "stream channels, DEKs and audit events arrive with the milestones that create them, \
         and no sweep is given the retention revisions would be measured against"
    );
}

#[tokio::test]
async fn a_pass_sweeps_every_record_family_with_the_sweep_batch() {
    let fixture = swept().await;

    let pass = sweepers(&fixture.backend, &local_clock(), shortest())
        .pass()
        .await;

    assert_eq!(
        pass,
        SweepPass {
            deleted: 2,
            failed: Vec::new(),
        },
        "the call's record with the result it kept, and the registration of the responder that served it"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        SWEPT
            .into_iter()
            .map(|kind| FakeCall::Sweep {
                kind,
                batch: housekeeping().sweep_batch,
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(
        fixture
            .backend
            .call(&fixture.call_id)
            .await
            .expect("the fake Backend answers the read"),
        None
    );
}

#[tokio::test]
async fn a_pass_run_twice_leaves_the_same_state_behind() {
    let fixture = swept().await;
    let clock = local_clock();
    let sweepers = sweepers(&fixture.backend, &clock, shortest());

    let first = sweepers.pass().await;
    let second = sweepers.pass().await;

    assert_eq!(first.deleted, 2);
    assert_eq!(
        second,
        SweepPass {
            deleted: 0,
            failed: Vec::new(),
        },
        "sweeping is idempotent"
    );
}

#[test]
fn two_passes_at_once_leave_the_same_state_behind() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a test runtime starts");
    let fixture = runtime.block_on(swept());
    let start = Barrier::new(2);

    let passes: Vec<SweepPass> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                        .expect("a sweeper runtime starts");
                    runtime.block_on(async {
                        let clock = local_clock();
                        let sweepers = sweepers(&fixture.backend, &clock, shortest());
                        start.wait();
                        sweepers.pass().await
                    })
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("the sweeper thread finishes"))
            .collect()
    });

    assert_eq!(
        passes.iter().map(|pass| pass.deleted).sum::<u64>(),
        2,
        "every record is deleted once, whichever node got to it: {passes:?}"
    );
    assert!(
        passes.iter().all(|pass| pass.failed.is_empty()),
        "{passes:?}"
    );
    assert_eq!(
        runtime
            .block_on(fixture.backend.call(&fixture.call_id))
            .expect("the fake Backend answers the read"),
        None
    );
}

#[tokio::test]
async fn a_record_family_the_backend_could_not_sweep_is_reported_and_the_rest_are_swept() {
    let fixture = swept().await;
    fixture.backend.fail(FailingMethod::Sweep, 1);

    let pass = sweepers(&fixture.backend, &local_clock(), shortest())
        .pass()
        .await;

    assert_eq!(
        pass,
        SweepPass {
            deleted: 2,
            failed: vec![SweepKind::Calls],
        },
        "one kind failing never keeps the others from being swept"
    );
}

#[tokio::test]
async fn a_sweep_whose_batch_is_zero_is_refused_by_the_backend() {
    let fixture = swept().await;
    let batchless = HousekeepingConfig {
        sweep_batch: 0,
        ..housekeeping()
    };

    let pass = Sweepers::new(&fixture.backend, &*local_clock(), &batchless, shortest())
        .pass()
        .await;

    assert_eq!(
        pass,
        SweepPass {
            deleted: 0,
            failed: SWEPT.to_vec(),
        }
    );
}

#[test]
fn a_backend_that_expires_its_own_records_is_swept_a_tenth_as_often() {
    let housekeeping = HousekeepingConfig {
        sweep_interval: ConfigDuration::from_secs(30),
        ..housekeeping()
    };

    assert_eq!(
        sweep_interval(&capabilities(false), &housekeeping),
        Duration::from_secs(30)
    );
    assert_eq!(
        sweep_interval(&capabilities(true), &housekeeping),
        Duration::from_secs(300),
        "deleting is only an optimisation where the Backend expires its own records"
    );
}

/// The wait of a sweeper that draws the shortest jitter: a fifth less than the thirty second interval.
const SHORTEST_WAIT: Duration = Duration::from_secs(24);
/// The wait of a sweeper that draws the longest jitter: a fifth more than the interval.
const LONGEST_WAIT: Duration = Duration::from_secs(36);
const ONE_MILLISECOND: Duration = Duration::from_millis(1);
const YIELDS: usize = 1000;

async fn until_sleepers(clock: &ManualClock, sleepers: usize) {
    for _ in 0..YIELDS {
        if clock.sleepers() == sleepers {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the sweeper never had {sleepers} sleepers on the clock");
}

fn stopping() -> (oneshot::Sender<()>, impl Future<Output = ()>) {
    let (stop, stopped) = oneshot::channel::<()>();
    (stop, async move {
        let _ = stopped.await;
    })
}

#[tokio::test(start_paused = true)]
async fn a_sweeper_passes_once_a_jittered_sweep_interval() {
    let fixture = swept().await;
    let clock = local_clock();
    let (stop, stopped) = stopping();

    let sweeping = sweepers(&fixture.backend, &clock, shortest());
    let ((), ()) = tokio::join!(sweeping.run_until(stopped), async {
        until_sleepers(&clock, 1).await;
        clock
            .advance(SHORTEST_WAIT - ONE_MILLISECOND)
            .expect("the test clock stays in range");
        tokio::task::yield_now().await;
        assert_eq!(
            (sweeps(&fixture.backend), clock.sleepers()),
            (0, 1),
            "not before the jittered wait"
        );
        clock
            .advance(ONE_MILLISECOND)
            .expect("the test clock stays in range");
        until_sleepers(&clock, 1).await;
        assert_eq!(
            sweeps(&fixture.backend),
            SWEPT.len(),
            "one pass, a fifth of the thirty second interval early"
        );
        stop.send(()).expect("the sweeper is still running");
    });
}

#[tokio::test(start_paused = true)]
async fn two_sweepers_with_different_jitters_do_not_pass_together() {
    let fixture = swept().await;
    let clock = local_clock();
    let (stop, stopped) = stopping();

    let sweeping = sweepers(&fixture.backend, &clock, longest());
    let ((), ()) = tokio::join!(sweeping.run_until(stopped), async {
        until_sleepers(&clock, 1).await;
        clock
            .advance(SHORTEST_WAIT)
            .expect("the test clock stays in range");
        tokio::task::yield_now().await;
        assert_eq!(
            (sweeps(&fixture.backend), clock.sleepers()),
            (0, 1),
            "this sweeper's wait is a fifth of the interval late, so it has not passed where the other had"
        );
        clock
            .advance(LONGEST_WAIT - SHORTEST_WAIT)
            .expect("the test clock stays in range");
        until_sleepers(&clock, 1).await;
        assert_eq!(
            sweeps(&fixture.backend),
            SWEPT.len(),
            "it passes once its own wait is over"
        );
        stop.send(()).expect("the sweeper is still running");
    });
}

#[tokio::test(start_paused = true)]
async fn a_sweeper_whose_wait_would_end_past_the_largest_time_ends_without_a_pass() {
    let fixture = swept().await;
    let nearly_the_last = Ts::try_from(i64::MAX).expect("the largest time is valid");
    let clock = ManualClock::new(nearly_the_last);

    sweepers(&fixture.backend, &clock, shortest())
        .run_until(std::future::pending())
        .await;

    assert_eq!((sweeps(&fixture.backend), clock.sleepers()), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn a_sweeper_told_to_stop_while_it_waits_ends_without_a_pass() {
    let fixture = swept().await;
    let clock = local_clock();
    let (stop, stopped) = stopping();

    let sweeping = sweepers(&fixture.backend, &clock, shortest());
    let ((), ()) = tokio::join!(sweeping.run_until(stopped), async {
        until_sleepers(&clock, 1).await;
        stop.send(()).expect("the sweeper is still running");
    });

    assert_eq!((sweeps(&fixture.backend), clock.sleepers()), (0, 0));
}

/// How many sweeps the Backend received.
fn sweeps(backend: &FakeBackend) -> usize {
    backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::Sweep { .. }))
        .count()
}

#[tokio::test]
async fn a_pass_sweeps_the_dedup_records_and_answers_after_the_calls_and_their_leases() {
    let fixture = swept().await;

    sweepers(&fixture.backend, &local_clock(), shortest())
        .pass()
        .await;

    let swept_kinds = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Sweep { kind, batch } = call {
                Some((kind, batch))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let batch = housekeeping().sweep_batch;
    assert_eq!(
        swept_kinds,
        [
            (SweepKind::Calls, batch),
            (SweepKind::Results, batch),
            (SweepKind::Registrations, batch),
            (SweepKind::Nodes, batch),
            (SweepKind::Dedup, batch),
            (SweepKind::Quotas, batch),
        ]
    );
}

#[tokio::test]
async fn a_pass_asks_the_backend_to_sweep_the_spent_rate_keys_and_stale_slots_of_quotas() {
    let fixture = swept().await;

    sweepers(&fixture.backend, &local_clock(), shortest())
        .pass()
        .await;

    assert!(
        SWEPT.contains(&SweepKind::Quotas),
        "the core loop sweeps quota keys"
    );
    assert!(fixture.backend.take_calls().contains(&FakeCall::Sweep {
        kind: SweepKind::Quotas,
        batch: housekeeping().sweep_batch,
    }));
}

#[tokio::test]
async fn a_quotas_sweep_that_fails_does_not_keep_the_other_families_from_being_swept() {
    let fixture = swept().await;
    fixture.backend.fail(FailingMethod::Sweep, 5);

    let pass = sweepers(&fixture.backend, &local_clock(), shortest())
        .pass()
        .await;

    assert_eq!(
        pass.failed,
        SWEPT.to_vec().into_iter().take(5).collect::<Vec<_>>()
    );
}
