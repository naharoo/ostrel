use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_gateway_proto::identifiers::{NodeId, Ts};
use tokio::sync::Notify;

use ostrel_core::metrics::{BuildInfo, Metrics};

use super::*;
use crate::node::drain::Switch;
use crate::node::readiness::ReadinessCheck;

fn a_ready_node() -> Arc<Readiness> {
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    ));
    let readiness = Arc::new(Readiness::starting(clock as Arc<dyn Clock>));
    for check in ReadinessCheck::ALL {
        readiness.satisfy(check);
    }
    readiness.backend_answered();
    readiness
}

/// What a node reports of its kinds: its metrics and the record of a kind given up.
fn a_report() -> KindsReport {
    KindsReport::new(Arc::new(Metrics::new(
        NodeId::generate(),
        false,
        &BuildInfo {
            version: "test",
            protocol: "ostrel.gateway.v1",
        },
    )))
}

/// What the exposition says the series of `name` for `kind` add up to; zero where there is none.
fn counted_of(report: &KindsReport, name: &str, kind: &str) -> f64 {
    report
        .metrics()
        .render()
        .lines()
        .filter(|line| {
            line.starts_with(&format!("{name}{{")) && line.contains(&format!("kind=\"{kind}\""))
        })
        .map(|line| {
            line.rsplit_once(' ')
                .expect("a series ends in its value")
                .1
                .parse::<f64>()
                .expect("a number")
        })
        .sum()
}

/// The node's clock, which stands still unless a test moves it.
fn a_clock() -> &'static ManualClock {
    Box::leak(Box::new(ManualClock::new(
        Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    )))
}

/// A kind that counts how often it was started and runs until it is told to stop.
fn counted(name: &str, starts: &Arc<AtomicUsize>, stop: &Stopper) -> KindLoop {
    let starts = Arc::clone(starts);
    let stop = stop.clone();
    KindLoop::new(name, move || {
        let _before = starts.fetch_add(1, Ordering::SeqCst);
        stop.clone().signal()
    })
}

/// Lets the other tasks run until `reached` holds. The yields are the failure bound of a wait on a condition,
/// never an order anything is decided by.
async fn until(reached: impl Fn() -> bool) {
    for _ in 0..10_000 {
        if reached() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the condition was never reached");
}

/// Waits for the kinds to end after the stop, which they do at once or never.
async fn ended(running: impl Future<Output = ()>) {
    tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .expect("the kinds ended once they were stopped");
}

#[tokio::test(start_paused = true)]
async fn every_kind_runs_on_a_task_of_its_own() {
    let switch = Switch::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kinds: Vec<KindLoop> = ["a", "b", "c"]
        .into_iter()
        .map(|name| {
            let seen = Arc::clone(&seen);
            let stop = switch.stopper();
            KindLoop::new(name, move || {
                let seen = Arc::clone(&seen);
                let stop = stop.clone();
                async move {
                    seen.lock().unwrap().push(tokio::task::id());
                    stop.signal().await;
                }
            })
        })
        .collect();
    let report = a_report();
    let running = run_kinds(kinds, switch.stopper(), a_ready_node(), a_clock(), &report);
    let mut running = std::pin::pin!(running);

    tokio::select! {
        () = &mut running => panic!("the kinds ended before they were stopped"),
        () = until(|| seen.lock().unwrap().len() == 3) => {}
    }
    switch.flip();
    ended(running).await;

    let mut ids = seen.lock().unwrap().clone();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3, "three kinds, three tasks");
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_panics_is_started_again_and_no_other_kind_is_touched() {
    let switch = Switch::new();
    let readiness = a_ready_node();
    let panicking = Arc::new(AtomicUsize::new(0));
    let steady = Arc::new(AtomicUsize::new(0));
    let flaky = {
        let starts = Arc::clone(&panicking);
        let stop = switch.stopper();
        KindLoop::new("flaky", move || {
            let before = starts.fetch_add(1, Ordering::SeqCst);
            let stop = stop.clone();
            async move {
                assert!(before > 0, "the first start panics");
                stop.signal().await;
            }
        })
    };
    let report = a_report();
    let running = run_kinds(
        vec![flaky, counted("steady", &steady, &switch.stopper())],
        switch.stopper(),
        Arc::clone(&readiness),
        a_clock(),
        &report,
    );
    let mut running = std::pin::pin!(running);

    tokio::select! {
        () = &mut running => panic!("the kinds ended before they were stopped"),
        () = until(|| panicking.load(Ordering::SeqCst) == 2) => {}
    }
    switch.flip();
    ended(running).await;

    assert_eq!(
        (
            panicking.load(Ordering::SeqCst),
            steady.load(Ordering::SeqCst)
        ),
        (2, 1),
        "the kind that panicked was started once more, the other never again"
    );
    assert_eq!(
        readiness.failing(),
        Vec::new(),
        "a restart leaves the node ready"
    );
}

/// A kind that panics at every start, and counts them.
fn always_panicking(starts: &Arc<AtomicUsize>) -> KindLoop {
    let starts = Arc::clone(starts);
    KindLoop::new("doomed", move || {
        let _before = starts.fetch_add(1, Ordering::SeqCst);
        async { panic!("the kind fails at every start") }
    })
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_keeps_panicking_is_given_up_and_the_node_is_not_ready_while_the_others_run() {
    let switch = Switch::new();
    let readiness = a_ready_node();
    let doomed = Arc::new(AtomicUsize::new(0));
    let steady = Arc::new(AtomicUsize::new(0));
    let report = a_report();
    let running = run_kinds(
        vec![
            always_panicking(&doomed),
            counted("steady", &steady, &switch.stopper()),
        ],
        switch.stopper(),
        Arc::clone(&readiness),
        a_clock(),
        &report,
    );
    let mut running = std::pin::pin!(running);

    tokio::select! {
        () = &mut running => panic!("the kinds ended before they were stopped"),
        () = until(|| !readiness.failing().is_empty()) => {}
    }
    tokio::select! {
        () = &mut running => panic!("the steady kind ended with the doomed one"),
        () = tokio::task::yield_now() => {}
    }
    switch.flip();
    ended(running).await;

    assert_eq!(
        doomed.load(Ordering::SeqCst),
        1 + RESTARTS_WITHIN_WINDOW,
        "the first start and the restarts the window allows, and none after"
    );
    assert_eq!(readiness.failing(), vec![ReadinessCheck::TasksRunning]);
    assert_eq!(steady.load(Ordering::SeqCst), 1);
    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_restarts_total", "doomed"),
        5.0
    );
    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_given_up_total", "doomed"),
        1.0
    );
    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_given_up_total", "steady"),
        0.0
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), report.first_given_up())
            .await
            .expect("the give-up was recorded"),
        "doomed"
    );
}

/// A kind whose start number `n` moves the node's `clock` by `pauses[n - 1]` (none past the list) and then
/// panics, until its start number `quiet_from`, which runs until it is stopped.
fn panicking_after_moves_of(
    clock: &'static ManualClock,
    pauses: &'static [Duration],
    quiet_from: usize,
    starts: &Arc<AtomicUsize>,
    stop: &Stopper,
) -> KindLoop {
    let starts = Arc::clone(starts);
    let stop = stop.clone();
    KindLoop::new("moving", move || {
        let start = starts.fetch_add(1, Ordering::SeqCst) + 1;
        let stop = stop.clone();
        async move {
            if start >= quiet_from {
                stop.signal().await;
                return;
            }
            if let Some(pause) = pauses.get(start - 1) {
                let _ = clock.advance(*pause).expect("the clock stays in range");
            }
            panic!("the kind fails at this start");
        }
    })
}

/// The start at which a kind that is started without end stops panicking, so that a restart rule that never
/// gives up fails a test on its count rather than spinning it.
const A_RUNAWAY_START: usize = 20;

const NINE_SECONDS: [Duration; 5] = [Duration::from_secs(9); 5];
const A_WINDOW_AND_A_SECOND: [Duration; 6] = [
    Duration::ZERO,
    Duration::ZERO,
    Duration::ZERO,
    Duration::ZERO,
    Duration::ZERO,
    Duration::from_secs(61),
];

#[tokio::test(start_paused = true)]
async fn a_sixth_panic_within_a_minute_of_the_nodes_clock_gives_the_kind_up() {
    let switch = Switch::new();
    let readiness = a_ready_node();
    let starts = Arc::new(AtomicUsize::new(0));
    let clock = a_clock();
    let moving = panicking_after_moves_of(
        clock,
        &NINE_SECONDS,
        A_RUNAWAY_START,
        &starts,
        &switch.stopper(),
    );

    let report = a_report();

    let running = run_kinds(
        vec![moving],
        switch.stopper(),
        Arc::clone(&readiness),
        clock,
        &report,
    );
    tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .expect("the kind was given up, which ends the kinds");

    assert_eq!(starts.load(Ordering::SeqCst), 1 + RESTARTS_WITHIN_WINDOW);
    assert_eq!(readiness.failing(), vec![ReadinessCheck::TasksRunning]);
}

#[tokio::test(start_paused = true)]
async fn restarts_older_than_a_minute_of_the_nodes_clock_do_not_count_against_a_kind() {
    let switch = Switch::new();
    let readiness = a_ready_node();
    let starts = Arc::new(AtomicUsize::new(0));
    let clock = a_clock();
    let moving = panicking_after_moves_of(
        clock,
        &A_WINDOW_AND_A_SECOND,
        RESTARTS_WITHIN_WINDOW + 2,
        &starts,
        &switch.stopper(),
    );
    let report = a_report();
    let running = run_kinds(
        vec![moving],
        switch.stopper(),
        Arc::clone(&readiness),
        clock,
        &report,
    );
    let mut running = std::pin::pin!(running);

    tokio::select! {
        () = &mut running => panic!("the kind ended before it was stopped"),
        () = until(|| starts.load(Ordering::SeqCst) == RESTARTS_WITHIN_WINDOW + 2) => {}
    }
    switch.flip();
    ended(running).await;

    assert_eq!(starts.load(Ordering::SeqCst), RESTARTS_WITHIN_WINDOW + 2);
    assert_eq!(readiness.failing(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_minute_the_nodes_clock_did_not_see_does_not_clear_the_restarts_of_a_kind() {
    let switch = Switch::new();
    let readiness = a_ready_node();
    let starts = Arc::new(AtomicUsize::new(0));
    let switch_stop = switch.stopper();
    let slow = {
        let starts = Arc::clone(&starts);
        KindLoop::new("slow", move || {
            let start = starts.fetch_add(1, Ordering::SeqCst) + 1;
            let stop = switch_stop.clone();
            async move {
                if start >= A_RUNAWAY_START {
                    stop.signal().await;
                }
                if start == RESTARTS_WITHIN_WINDOW + 1 {
                    tokio::time::sleep(RESTART_WINDOW + Duration::from_secs(1)).await;
                }
                panic!("the kind fails at every start");
            }
        })
    };

    let report = a_report();

    let running = run_kinds(
        vec![slow],
        switch.stopper(),
        Arc::clone(&readiness),
        a_clock(),
        &report,
    );
    tokio::time::timeout(Duration::from_secs(600), running)
        .await
        .expect("the kind was given up, which ends the kinds");

    assert_eq!(starts.load(Ordering::SeqCst), 1 + RESTARTS_WITHIN_WINDOW);
    assert_eq!(readiness.failing(), vec![ReadinessCheck::TasksRunning]);
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_panics_once_the_node_is_stopping_is_not_started_again() {
    let switch = Switch::new();
    let starts = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(Notify::new());
    let finishing = {
        let starts = Arc::clone(&starts);
        let release = Arc::clone(&release);
        KindLoop::new("finishing", move || {
            let _before = starts.fetch_add(1, Ordering::SeqCst);
            let release = Arc::clone(&release);
            async move {
                release.notified().await;
                panic!("the pass in flight fails while the node stops");
            }
        })
    };
    let readiness = a_ready_node();
    let report = a_report();
    let running = run_kinds(
        vec![finishing],
        switch.stopper(),
        Arc::clone(&readiness),
        a_clock(),
        &report,
    );
    let mut running = std::pin::pin!(running);
    tokio::select! {
        () = &mut running => panic!("the kind ended before it was stopped"),
        () = until(|| starts.load(Ordering::SeqCst) == 1) => {}
    }

    switch.flip();
    release.notify_one();
    ended(running).await;

    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(
        readiness.failing(),
        Vec::new(),
        "a panic while stopping is no reason to withdraw readiness the drain withdrew already"
    );
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_ends_while_the_node_serves_is_not_started_again_and_the_node_is_not_ready() {
    let switch = Switch::new();
    let readiness = a_ready_node();
    let starts = Arc::new(AtomicUsize::new(0));
    let ending = {
        let starts = Arc::clone(&starts);
        KindLoop::new("ending", move || {
            let _before = starts.fetch_add(1, Ordering::SeqCst);
            std::future::ready(())
        })
    };

    let report = a_report();

    run_kinds(
        vec![ending],
        switch.stopper(),
        Arc::clone(&readiness),
        a_clock(),
        &report,
    )
    .await;

    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(readiness.failing(), vec![ReadinessCheck::TasksRunning]);
}

#[tokio::test(start_paused = true)]
async fn dropping_the_kinds_drops_their_tasks() {
    let switch = Switch::new();
    let starts = Arc::new(AtomicUsize::new(0));
    let alive = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    let report = a_report();
    let running = run_kinds(
        vec![counted("held", &starts, &switch.stopper())],
        switch.stopper(),
        a_ready_node(),
        a_clock(),
        &report,
    );
    let mut running = Box::pin(running);
    tokio::select! {
        () = &mut running => panic!("the kind ended before it was stopped"),
        () = until(|| starts.load(Ordering::SeqCst) == 1) => {}
    }

    drop(running);

    until(|| {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
            == alive
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_ends_while_the_node_serves_is_counted_as_given_up_and_never_as_restarted() {
    let switch = Switch::new();
    let report = a_report();
    let running = run_kinds(
        vec![KindLoop::new("ended", || async {})],
        switch.stopper(),
        a_ready_node(),
        a_clock(),
        &report,
    );

    ended(running).await;

    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_given_up_total", "ended"),
        1.0
    );
    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_restarts_total", "ended"),
        0.0
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), report.first_given_up())
            .await
            .expect("the give-up was recorded"),
        "ended"
    );
}

#[tokio::test(start_paused = true)]
async fn a_restart_is_counted_and_a_kind_that_never_failed_counts_nothing() {
    let switch = Switch::new();
    let report = a_report();
    let starts = Arc::new(AtomicUsize::new(0));
    let panicked_once = {
        let starts = Arc::clone(&starts);
        let stop = switch.stopper();
        KindLoop::new("flaky", move || {
            let first = starts.fetch_add(1, Ordering::SeqCst) == 0;
            let stop = stop.clone();
            async move {
                assert!(!first, "the first start fails");
                stop.signal().await;
            }
        })
    };
    let steady = Arc::new(AtomicUsize::new(0));
    let running = run_kinds(
        vec![panicked_once, counted("steady", &steady, &switch.stopper())],
        switch.stopper(),
        a_ready_node(),
        a_clock(),
        &report,
    );
    let mut running = std::pin::pin!(running);

    tokio::select! {
        () = &mut running => panic!("the kinds ended before they were stopped"),
        () = until(|| starts.load(Ordering::SeqCst) == 2) => {}
    }
    switch.flip();
    ended(running).await;

    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_restarts_total", "flaky"),
        1.0
    );
    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_restarts_total", "steady"),
        0.0
    );
    assert_eq!(
        counted_of(&report, "ostrel_housekeeping_given_up_total", "flaky"),
        0.0
    );
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_never_failed_has_both_of_its_series_at_zero_from_the_start() {
    let switch = Switch::new();
    let report = a_report();
    let steady = Arc::new(AtomicUsize::new(0));
    let running = run_kinds(
        vec![counted("steady", &steady, &switch.stopper())],
        switch.stopper(),
        a_ready_node(),
        a_clock(),
        &report,
    );
    let mut running = std::pin::pin!(running);

    tokio::select! {
        () = &mut running => panic!("the kinds ended before they were stopped"),
        () = until(|| steady.load(Ordering::SeqCst) == 1) => {}
    }
    let exposition = report.metrics().render();
    switch.flip();
    ended(running).await;

    for family in ["restarts", "given_up"] {
        let series = format!("ostrel_housekeeping_{family}_total{{");
        let line = exposition
            .lines()
            .find(|line| line.starts_with(&series) && line.contains("kind=\"steady\""))
            .unwrap_or_else(|| panic!("no series {series} of steady in {exposition}"));
        assert!(line.ends_with(" 0"), "{line}");
    }
}

#[tokio::test]
async fn a_node_asked_to_stop_with_no_kind_given_up_ends_stopped() {
    let report = a_report();

    let ending = report.until_ending(std::future::ready(())).await;

    assert_eq!(ending, Ending::Stopped);
}

#[tokio::test]
async fn a_node_whose_kind_was_given_up_before_it_was_asked_to_stop_ends_with_that_kind() {
    let report = a_report();
    report.gave_up("sweeper:audit");

    let ending = report.until_ending(std::future::pending()).await;

    assert_eq!(
        ending,
        Ending::GivenUp {
            kind: "sweeper:audit".to_owned()
        }
    );
}

#[tokio::test]
async fn a_node_asked_to_stop_after_a_kind_was_given_up_ends_with_the_kind_and_the_first_one() {
    let report = a_report();
    report.gave_up("reaper:queue");
    report.gave_up("sweeper:audit");

    let ending = report.until_ending(std::future::ready(())).await;

    assert_eq!(
        ending,
        Ending::GivenUp {
            kind: "reaper:queue".to_owned()
        }
    );
}

#[tokio::test]
async fn a_kind_given_up_while_the_node_waits_ends_it_with_that_kind_and_a_stop_does_not() {
    let report = Arc::new(a_report());
    let waiting = {
        let report = Arc::clone(&report);
        tokio::spawn(async move { report.until_ending(std::future::pending()).await })
    };

    report.gave_up("sweeper:nodes");

    assert_eq!(
        waiting.await.expect("the wait ended"),
        Ending::GivenUp {
            kind: "sweeper:nodes".to_owned()
        }
    );
}

#[test]
fn an_ending_that_is_a_stop_is_a_node_that_ran_and_a_given_up_kind_is_the_abort_that_names_it() {
    assert_eq!(
        Ending::Stopped.result().expect("a stop is a run"),
        Started::Ran
    );
    let aborted = Ending::GivenUp {
        kind: "sweeper:audit".to_owned(),
    }
    .result()
    .expect_err("a given up kind aborts");
    assert!(
        matches!(&aborted, StartupAbort::HousekeepingGivenUp { kind } if kind == "sweeper:audit"),
        "{aborted:?}"
    );
}
