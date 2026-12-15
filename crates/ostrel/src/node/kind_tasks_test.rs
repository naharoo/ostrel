use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_proto::identifiers::Ts;
use tokio::sync::Notify;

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
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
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
    let running = run_kinds(kinds, switch.stopper(), a_ready_node());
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
    let running = run_kinds(
        vec![flaky, counted("steady", &steady, &switch.stopper())],
        switch.stopper(),
        Arc::clone(&readiness),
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
    let running = run_kinds(
        vec![
            always_panicking(&doomed),
            counted("steady", &steady, &switch.stopper()),
        ],
        switch.stopper(),
        Arc::clone(&readiness),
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
}

#[tokio::test(start_paused = true)]
async fn restarts_older_than_the_window_do_not_count_against_a_kind() {
    let switch = Switch::new();
    let readiness = a_ready_node();
    let starts = Arc::new(AtomicUsize::new(0));
    let started_again = Arc::new(Notify::new());
    let slow = {
        let starts = Arc::clone(&starts);
        let stop = switch.stopper();
        let started_again = Arc::clone(&started_again);
        KindLoop::new("slow", move || {
            let start = starts.fetch_add(1, Ordering::SeqCst) + 1;
            let stop = stop.clone();
            if start == RESTARTS_WITHIN_WINDOW + 2 {
                started_again.notify_one();
            }
            async move {
                assert!(
                    start > RESTARTS_WITHIN_WINDOW,
                    "the first starts fail at once"
                );
                if start == RESTARTS_WITHIN_WINDOW + 1 {
                    tokio::time::sleep(RESTART_WINDOW + Duration::from_secs(1)).await;
                    panic!("the sixth start fails a window later");
                }
                stop.signal().await;
            }
        })
    };
    let running = run_kinds(vec![slow], switch.stopper(), Arc::clone(&readiness));
    let mut running = std::pin::pin!(running);

    tokio::select! {
        () = &mut running => panic!("the kind ended before it was stopped"),
        () = started_again.notified() => {}
    }
    switch.flip();
    ended(running).await;

    assert_eq!(starts.load(Ordering::SeqCst), RESTARTS_WITHIN_WINDOW + 2);
    assert_eq!(readiness.failing(), Vec::new());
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
    let running = run_kinds(vec![finishing], switch.stopper(), Arc::clone(&readiness));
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

    run_kinds(vec![ending], switch.stopper(), Arc::clone(&readiness)).await;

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
    let running = run_kinds(
        vec![counted("held", &starts, &switch.stopper())],
        switch.stopper(),
        a_ready_node(),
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
