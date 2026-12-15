use std::sync::Barrier;
use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_backend::types::{AttemptResult, Capabilities, SweepKind};
use ostrel_config::{ConfigDuration, HousekeepingConfig};

use super::*;
use crate::jitter::IntervalJitter;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{CallFixture, CallSettings, config, local_clock, until_waiting_on};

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
            SweepKind::Streams,
            SweepKind::Audit,
            SweepKind::Revisions,
        ]
    );
    assert_eq!(
        SweepKind::ALL
            .into_iter()
            .filter(|kind| !SWEPT.contains(kind))
            .collect::<Vec<_>>(),
        vec![SweepKind::Deks],
        "DEKs arrive with the milestone that creates them"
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

const A_MICROSECOND: Duration = Duration::from_micros(1);

/// Runs a sweeper whose wait is `wait` on a clock that stands still until the test moves it, and shows that it
/// passes at the instant its wait ends and not a microsecond before, then again a whole wait after the start of
/// that pass.
async fn passes_when_the_clock_reaches_its_wait(jitter: IntervalJitter<'static>, wait: Duration) {
    let just_short = wait
        .checked_sub(A_MICROSECOND)
        .expect("a wait is longer than a microsecond");
    let fixture = swept().await;
    let clock = local_clock();
    let sweepers = sweepers(&fixture.backend, &clock, jitter);
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&clock, "the sweeper").await;
        let mut passes = Vec::new();
        passes.push(sweeps(&fixture.backend));
        clock.advance(just_short).unwrap();
        passes.push(sweeps(&fixture.backend));
        assert_eq!(clock.sleepers(), 1, "the sweeper is still waiting, unwoken");
        clock.advance(A_MICROSECOND).unwrap();
        until_waiting_on(&clock, "the sweeper after its first pass").await;
        passes.push(sweeps(&fixture.backend));
        clock.advance(just_short).unwrap();
        passes.push(sweeps(&fixture.backend));
        assert_eq!(clock.sleepers(), 1, "the sweeper is still waiting, unwoken");
        clock.advance(A_MICROSECOND).unwrap();
        until_waiting_on(&clock, "the sweeper after its second pass").await;
        passes.push(sweeps(&fixture.backend));
        stop.notify_one();
        passes
    };

    let ((), passes) = tokio::join!(sweepers.run_until(stop.notified()), scenario);

    assert_eq!(
        passes,
        [0, 0, SWEPT.len(), 0, SWEPT.len()],
        "no sweep while the clock stood still or a microsecond short, one pass at the instant, the next a wait on"
    );
}

#[tokio::test(start_paused = true)]
async fn a_sweeper_passes_when_the_clock_reaches_the_interval_a_fifth_short() {
    passes_when_the_clock_reaches_its_wait(shortest(), Duration::from_secs(24)).await;
}

#[tokio::test(start_paused = true)]
async fn a_sweeper_whose_jitter_is_longest_passes_when_the_clock_reaches_the_interval_a_fifth_long()
{
    passes_when_the_clock_reaches_its_wait(longest(), Duration::from_secs(36)).await;
}

#[tokio::test(start_paused = true)]
async fn a_sweeper_told_to_stop_while_it_waits_ends_without_a_tick() {
    let fixture = swept().await;
    let clock = local_clock();

    sweepers(&fixture.backend, &clock, shortest())
        .run_until(std::future::ready(()))
        .await;

    assert_eq!(sweeps(&fixture.backend), 0);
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
            (SweepKind::Streams, batch),
            (SweepKind::Audit, batch),
            (SweepKind::Revisions, batch),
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

#[test]
fn sweepers_can_be_shared_between_the_tasks_of_a_runtime() {
    fn shared<T: Send + Sync>() {}

    shared::<Sweepers<'static>>();
}

/// The families the Backend was asked to sweep, in order.
fn swept_kinds(backend: &FakeBackend) -> Vec<SweepKind> {
    backend
        .take_calls()
        .iter()
        .filter_map(|call| {
            if let FakeCall::Sweep { kind, .. } = call {
                Some(*kind)
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn the_sweeper_of_one_family_sweeps_that_family_and_no_other() {
    let fixture = swept().await;
    let clock = local_clock();
    let sweepers = sweepers(&fixture.backend, &clock, shortest());
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&clock, "the sweeper of one family").await;
        clock.advance(Duration::from_secs(24)).unwrap();
        until_waiting_on(&clock, "the sweeper of one family after its pass").await;
        stop.notify_one();
    };

    let ((), ()) = tokio::join!(
        sweepers.run_kind_until(SweepKind::Quotas, stop.notified()),
        scenario
    );

    assert_eq!(swept_kinds(&fixture.backend), vec![SweepKind::Quotas]);
}

#[tokio::test(start_paused = true)]
async fn a_sweep_of_one_family_the_backend_does_not_execute_answers_that_error() {
    let fixture = swept().await;
    fixture.backend.fail(FailingMethod::Sweep, 1);
    let clock = local_clock();

    let pass = sweepers(&fixture.backend, &clock, shortest())
        .sweep(SweepKind::Calls)
        .await;

    assert_eq!(
        pass.map_err(|error| error.to_string()),
        Err("backend operation not executed".to_owned())
    );
}

#[tokio::test(start_paused = true)]
async fn the_sweeper_of_one_family_whose_pass_fails_waits_for_its_next_pass_and_sweeps_again() {
    let fixture = swept().await;
    fixture.backend.fail(FailingMethod::Sweep, 1);
    let clock = local_clock();
    let sweepers = sweepers(&fixture.backend, &clock, shortest());
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&clock, "the sweeper of one family").await;
        clock.advance(Duration::from_secs(24)).unwrap();
        until_waiting_on(&clock, "the sweeper of one family after its failed pass").await;
        let after_the_failed_pass = swept_kinds(&fixture.backend);
        clock.advance(Duration::from_secs(24)).unwrap();
        until_waiting_on(&clock, "the sweeper of one family after its next pass").await;
        stop.notify_one();
        after_the_failed_pass
    };

    let ((), after_the_failed_pass) = tokio::join!(
        sweepers.run_kind_until(SweepKind::Calls, stop.notified()),
        scenario
    );

    assert_eq!(after_the_failed_pass, vec![SweepKind::Calls]);
    assert_eq!(swept_kinds(&fixture.backend), vec![SweepKind::Calls]);
}

#[tokio::test(start_paused = true)]
async fn a_pass_of_one_family_answers_how_many_records_it_deleted() {
    let fixture = swept().await;
    let clock = local_clock();

    let pass = sweepers(&fixture.backend, &clock, shortest())
        .sweep(SweepKind::Calls)
        .await;

    assert_eq!(pass.expect("the sweep answers"), 1);
}
