use std::time::Duration;

use super::*;

/// Meets the condition, which for the Backend's means that it answered at `now`.
fn satisfy(readiness: &Readiness, check: ReadinessCheck, now: Instant) {
    if check == ReadinessCheck::BackendReachable {
        readiness.backend_answered(now);
    } else {
        readiness.satisfy(check);
    }
}

/// A node that has passed every step of its startup.
fn ready() -> (Readiness, Instant) {
    let now = Instant::now();
    let readiness = Readiness::starting();
    for check in ReadinessCheck::ALL {
        satisfy(&readiness, check, now);
    }
    (readiness, now)
}

#[test]
fn a_node_that_has_not_started_fails_every_check() {
    let readiness = Readiness::starting();

    assert_eq!(readiness.failing(Instant::now()), ReadinessCheck::ALL);
}

#[test]
fn a_node_that_passed_every_step_fails_none() {
    let (readiness, now) = ready();

    assert_eq!(readiness.failing(now), []);
}

#[test]
fn every_check_fails_on_its_own() {
    for withheld in ReadinessCheck::ALL {
        let now = Instant::now();
        let readiness = Readiness::starting();
        for check in ReadinessCheck::ALL {
            if check != withheld {
                satisfy(&readiness, check, now);
            }
        }

        assert_eq!(
            readiness.failing(now),
            [withheld],
            "{withheld:?} is the only check that does not hold"
        );
    }
}

#[test]
fn a_backend_that_has_not_answered_within_the_freshness_window_fails_its_check() {
    let (readiness, now) = ready();

    assert_eq!(readiness.failing(now + BACKEND_FRESHNESS), []);
    assert_eq!(
        readiness.failing(now + BACKEND_FRESHNESS + Duration::from_millis(1)),
        [ReadinessCheck::BackendReachable]
    );
}

#[test]
fn a_backend_that_answers_again_satisfies_its_check_again() {
    let (readiness, now) = ready();
    let stale = now + BACKEND_FRESHNESS + Duration::from_secs(1);

    assert_eq!(
        readiness.failing(stale),
        [ReadinessCheck::BackendReachable],
        "it went quiet"
    );
    readiness.backend_answered(stale);
    assert_eq!(readiness.failing(stale), []);
}

#[test]
fn draining_withdraws_the_check_that_says_the_node_is_not_draining() {
    let (readiness, now) = ready();

    readiness.withdraw(ReadinessCheck::NotDraining);

    assert_eq!(readiness.failing(now), [ReadinessCheck::NotDraining]);
}

#[test]
fn satisfying_a_check_twice_satisfies_it_once() {
    let (readiness, now) = ready();

    readiness.satisfy(ReadinessCheck::ContractsLoaded);

    assert_eq!(readiness.failing(now), []);
}

#[test]
fn every_check_is_named_for_the_condition_it_stands_for() {
    assert_eq!(
        ReadinessCheck::ALL.map(ReadinessCheck::name),
        [
            "backend_reachable",
            "contracts_loaded",
            "signing_keys_loaded",
            "config_valid",
            "not_draining",
            "tasks_running",
        ]
    );
}

#[test]
fn a_task_that_ended_withdraws_the_check_that_says_the_nodes_tasks_run() {
    let (readiness, now) = ready();

    readiness.withdraw(ReadinessCheck::TasksRunning);

    assert_eq!(readiness.failing(now), [ReadinessCheck::TasksRunning]);
}

#[test]
fn a_node_that_has_not_started_its_tasks_is_not_ready() {
    let (readiness, now) = ready();
    let starting = Readiness::starting();
    starting.backend_answered(now);
    for check in ReadinessCheck::ALL {
        if check != ReadinessCheck::TasksRunning {
            starting.satisfy(check);
        }
    }

    assert_eq!(starting.failing(now), [ReadinessCheck::TasksRunning]);
    assert_eq!(readiness.failing(now), []);
}
