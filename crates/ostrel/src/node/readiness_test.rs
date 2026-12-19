use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_gateway_proto::identifiers::Ts;

use super::*;

const A_MICROSECOND: Duration = Duration::from_micros(1);

fn a_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    ))
}

/// Meets the condition, which for the Backend's means that it answered now.
fn satisfy(readiness: &Readiness, check: ReadinessCheck) {
    if check == ReadinessCheck::BackendReachable {
        readiness.backend_answered();
    } else {
        readiness.satisfy(check);
    }
}

/// A node that has passed every step of its startup, and the clock it is judged on.
fn ready() -> (Readiness, Arc<ManualClock>) {
    let clock = a_clock();
    let readiness = Readiness::starting(Arc::clone(&clock) as Arc<dyn Clock>);
    for check in ReadinessCheck::ALL {
        satisfy(&readiness, check);
    }
    (readiness, clock)
}

/// One poll of `waiting` that wakes nobody.
fn polled_once(waiting: std::pin::Pin<&mut impl Future<Output = ()>>) -> std::task::Poll<()> {
    waiting.poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

#[tokio::test]
async fn waiting_for_a_condition_does_not_end_while_it_does_not_hold() {
    let readiness = Readiness::starting(a_clock());
    readiness.satisfy(ReadinessCheck::ConfigValid);
    let mut waiting = std::pin::pin!(readiness.until_satisfied(ReadinessCheck::ContractsLoaded));

    let polled = polled_once(waiting.as_mut());

    assert_eq!(polled, std::task::Poll::Pending);
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_condition_ends_once_it_holds() {
    let readiness = Readiness::starting(a_clock());
    let mut waiting = std::pin::pin!(readiness.until_satisfied(ReadinessCheck::ContractsLoaded));
    let before = polled_once(waiting.as_mut());

    readiness.satisfy(ReadinessCheck::ContractsLoaded);
    let after = tokio::time::timeout(Duration::from_hours(1), waiting).await;

    assert_eq!(
        (before, after),
        (std::task::Poll::Pending, Ok(())),
        "pending while the condition does not hold, done as soon as it does"
    );
}

#[tokio::test]
async fn waiting_for_a_condition_that_already_holds_ends_at_once() {
    let readiness = Readiness::starting(a_clock());
    readiness.satisfy(ReadinessCheck::ContractsLoaded);
    let mut waiting = std::pin::pin!(readiness.until_satisfied(ReadinessCheck::ContractsLoaded));

    let polled = polled_once(waiting.as_mut());

    assert_eq!(polled, std::task::Poll::Ready(()));
}

#[test]
fn a_node_that_has_not_started_fails_every_check() {
    let readiness = Readiness::starting(a_clock());

    assert_eq!(readiness.failing(), ReadinessCheck::ALL);
}

#[test]
fn a_node_that_passed_every_step_fails_none() {
    let (readiness, _clock) = ready();

    assert_eq!(readiness.failing(), []);
}

#[test]
fn every_check_fails_on_its_own() {
    for withheld in ReadinessCheck::ALL {
        let readiness = Readiness::starting(a_clock());
        for check in ReadinessCheck::ALL {
            if check != withheld {
                satisfy(&readiness, check);
            }
        }

        assert_eq!(
            readiness.failing(),
            [withheld],
            "{withheld:?} is the only check that does not hold"
        );
    }
}

#[test]
fn a_backend_that_has_not_answered_within_the_freshness_window_of_the_clock_fails_its_check() {
    let (readiness, clock) = ready();

    clock
        .advance(BACKEND_FRESHNESS)
        .expect("the test clock stays in range");
    let at_the_edge = readiness.failing();
    clock
        .advance(A_MICROSECOND)
        .expect("the test clock stays in range");
    let a_microsecond_past = readiness.failing();

    assert_eq!(
        (at_the_edge, a_microsecond_past),
        (Vec::new(), vec![ReadinessCheck::BackendReachable])
    );
}

/// A clock whose time follows the host's wall clock, as the system clock's does, and whose monotonic reading does
/// not.
struct HostClock {
    time: Mutex<Ts>,
    monotonic: Mutex<Duration>,
}

impl HostClock {
    fn step_wall_forward(&self, by: Duration) {
        let mut time = self.time.lock().unwrap();
        *time = Ts::try_from(time.unix_micros() + i64::try_from(by.as_micros()).unwrap()).unwrap();
    }

    fn pass(&self, by: Duration) {
        *self.monotonic.lock().unwrap() += by;
    }
}

impl Clock for HostClock {
    fn now(&self) -> Ts {
        *self.time.lock().unwrap()
    }

    fn monotonic_now(&self) -> Duration {
        *self.monotonic.lock().unwrap()
    }

    fn sleep_until(&self, _until: Ts) -> ostrel_backend::Sleep<'_> {
        Box::pin(std::future::pending())
    }
}

/// A node that has passed every step of its startup on a host clock, which has read ten seconds of monotonic time.
fn ready_on_a_host_clock() -> (Readiness, Arc<HostClock>) {
    let clock = Arc::new(HostClock {
        time: Mutex::new(Ts::try_from(1_800_000_000_000_000).expect("an instant")),
        monotonic: Mutex::new(Duration::from_secs(10)),
    });
    let readiness = Readiness::starting(Arc::clone(&clock) as Arc<dyn Clock>);
    for check in ReadinessCheck::ALL {
        satisfy(&readiness, check);
    }
    (readiness, clock)
}

#[test]
fn a_host_wall_clock_stepped_forward_does_not_age_a_backend_that_answered_a_moment_ago() {
    let (readiness, clock) = ready_on_a_host_clock();

    clock.step_wall_forward(Duration::from_hours(1));
    clock.pass(A_MICROSECOND);

    assert_eq!(readiness.failing(), []);
}

#[test]
fn a_backend_that_stays_quiet_past_the_window_of_the_monotonic_reading_fails_its_check() {
    let (readiness, clock) = ready_on_a_host_clock();

    clock.pass(BACKEND_FRESHNESS);
    let at_the_edge = readiness.failing();
    clock.pass(A_MICROSECOND);
    let a_microsecond_past = readiness.failing();

    assert_eq!(
        (at_the_edge, a_microsecond_past),
        (Vec::new(), vec![ReadinessCheck::BackendReachable])
    );
}

#[test]
fn a_backend_that_answers_again_satisfies_its_check_again() {
    let (readiness, clock) = ready();
    clock
        .advance(BACKEND_FRESHNESS + Duration::from_secs(1))
        .expect("the test clock stays in range");

    let went_quiet = readiness.failing();
    readiness.backend_answered();

    assert_eq!(went_quiet, [ReadinessCheck::BackendReachable]);
    assert_eq!(readiness.failing(), []);
}

#[test]
fn the_instant_the_backend_last_answered_is_the_clock_s_monotonic_reading_then() {
    let (readiness, clock) = ready();
    let first = clock.monotonic_now();
    clock
        .advance(Duration::from_secs(2))
        .expect("the test clock stays in range");
    readiness.backend_answered();

    assert_eq!(
        (
            first,
            readiness.backend_answered_at(),
            Readiness::starting(a_clock()).backend_answered_at()
        ),
        (first, Some(clock.monotonic_now()), None)
    );
}

#[test]
fn draining_withdraws_the_check_that_says_the_node_is_not_draining() {
    let (readiness, _clock) = ready();

    readiness.withdraw(ReadinessCheck::NotDraining);

    assert_eq!(readiness.failing(), [ReadinessCheck::NotDraining]);
}

#[test]
fn satisfying_a_check_twice_satisfies_it_once() {
    let (readiness, _clock) = ready();

    readiness.satisfy(ReadinessCheck::ContractsLoaded);

    assert_eq!(readiness.failing(), []);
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
    let (readiness, _clock) = ready();

    readiness.withdraw(ReadinessCheck::TasksRunning);

    assert_eq!(readiness.failing(), [ReadinessCheck::TasksRunning]);
}

#[test]
fn a_node_that_has_not_started_its_tasks_is_not_ready() {
    let (readiness, _clock) = ready();
    let starting = Readiness::starting(a_clock());
    starting.backend_answered();
    for check in ReadinessCheck::ALL {
        if check != ReadinessCheck::TasksRunning {
            starting.satisfy(check);
        }
    }

    assert_eq!(starting.failing(), [ReadinessCheck::TasksRunning]);
    assert_eq!(readiness.failing(), []);
}

#[test]
fn a_node_is_draining_once_it_withdrew_not_draining_and_never_before() {
    let (readiness, _clock) = ready();
    assert!(!readiness.is_draining());

    readiness.withdraw(ReadinessCheck::TasksRunning);
    assert!(!readiness.is_draining(), "a task given up is not a drain");

    readiness.withdraw(ReadinessCheck::NotDraining);
    assert!(readiness.is_draining());
}

#[test]
fn a_node_that_has_not_finished_starting_is_not_draining() {
    let readiness = Readiness::starting(a_clock() as Arc<dyn Clock>);

    assert!(!readiness.is_draining());
}
