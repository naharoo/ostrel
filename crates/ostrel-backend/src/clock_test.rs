use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

#[test]
fn manual_clock_starts_at_its_start_time() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_advance_moves_forward_by_the_duration() {
    let clock = ManualClock::new(ts(1_000));

    let advanced = clock.advance(Duration::from_micros(1_500));

    assert_eq!(advanced, Ok(ts(2_500)));
    assert_eq!(clock.now(), ts(2_500));
}

#[test]
fn manual_clock_advance_by_zero_keeps_the_time() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.advance(Duration::ZERO), Ok(ts(1_000)));
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_advance_reaches_the_largest_time() {
    let clock = ManualClock::new(ts(i64::MAX - 1));

    assert_eq!(clock.advance(Duration::from_micros(1)), Ok(ts(i64::MAX)));
}

#[test]
fn manual_clock_advance_rejects_passing_the_largest_time() {
    let clock = ManualClock::new(ts(i64::MAX - 1));
    let by = Duration::from_micros(2);

    assert_eq!(
        clock.advance(by),
        Err(ManualClockError::Overflow {
            current: ts(i64::MAX - 1),
            by
        })
    );
    assert_eq!(clock.now(), ts(i64::MAX - 1));
}

#[test]
fn manual_clock_advance_rejects_a_duration_beyond_the_time_range() {
    let clock = ManualClock::new(Ts::UNIX_EPOCH);

    assert_eq!(
        clock.advance(Duration::from_secs(u64::MAX)),
        Err(ManualClockError::Overflow {
            current: Ts::UNIX_EPOCH,
            by: Duration::from_secs(u64::MAX)
        })
    );
}

#[test]
fn manual_clock_advance_rejects_a_fraction_of_a_microsecond() {
    let clock = ManualClock::new(ts(1_000));
    let by = Duration::from_nanos(1_500);

    assert_eq!(
        clock.advance(by),
        Err(ManualClockError::NotWholeMicroseconds { by })
    );
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_set_moves_forward_to_the_time() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.set(ts(5_000)), Ok(()));
    assert_eq!(clock.now(), ts(5_000));
}

#[test]
fn manual_clock_set_to_the_current_time_is_allowed() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.set(ts(1_000)), Ok(()));
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_set_rejects_going_backwards() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(
        clock.set(ts(999)),
        Err(ManualClockError::Backwards {
            current: ts(1_000),
            requested: ts(999)
        })
    );
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_is_observed_through_the_clock_port() {
    let manual = Arc::new(ManualClock::new(ts(1_000)));
    let port: Arc<dyn Clock> = Arc::<ManualClock>::clone(&manual);

    manual.advance(Duration::from_micros(10)).unwrap();

    assert_eq!(port.now(), ts(1_010));
}

#[test]
fn system_time_at_the_unix_epoch_is_backend_time_zero() {
    assert_eq!(ts_from_system_time(UNIX_EPOCH), Ok(Ts::UNIX_EPOCH));
}

#[test]
fn system_time_converts_to_microseconds() {
    let time = UNIX_EPOCH + Duration::from_micros(1_700_000_000_123_456);

    assert_eq!(ts_from_system_time(time), Ok(ts(1_700_000_000_123_456)));
}

#[test]
fn system_time_drops_the_fraction_of_a_microsecond() {
    let time = UNIX_EPOCH + Duration::from_nanos(1_999);

    assert_eq!(ts_from_system_time(time), Ok(ts(1)));
}

#[test]
fn system_time_before_the_unix_epoch_is_rejected() {
    let time = UNIX_EPOCH - Duration::from_secs(1);

    assert_eq!(
        ts_from_system_time(time),
        Err(SystemClockError::BeforeUnixEpoch)
    );
}

#[test]
fn system_time_at_the_largest_backend_time_is_accepted() {
    let largest = i64::MAX.unsigned_abs();
    let time = UNIX_EPOCH
        .checked_add(Duration::from_micros(largest))
        .unwrap();

    assert_eq!(ts_from_system_time(time), Ok(ts(i64::MAX)));
}

#[test]
fn system_time_beyond_the_largest_backend_time_is_rejected() {
    let beyond = i64::MAX.unsigned_abs() + 1;
    let time = UNIX_EPOCH
        .checked_add(Duration::from_micros(beyond))
        .unwrap();

    assert_eq!(
        ts_from_system_time(time),
        Err(SystemClockError::BeyondLargestTime)
    );
}

#[test]
fn a_clock_with_no_wall_clock_of_its_own_reads_the_same_wall_time_as_its_time() {
    let clock = ManualClock::new(ts(7_000_000));

    assert_eq!(clock.wall_now(), ts(7_000_000));
}

#[test]
fn a_manual_clock_reads_its_own_time_as_its_monotonic_reading() {
    let clock = ManualClock::new(ts(7_000_000));
    let first = clock.monotonic_now();

    clock.advance(Duration::from_micros(3)).unwrap();

    assert_eq!(
        (first, clock.monotonic_now()),
        (
            Duration::from_micros(7_000_000),
            Duration::from_micros(7_000_003)
        )
    );
}

#[test]
fn system_clock_reads_the_system_time() {
    let before = ts_from_system_time(SystemTime::now()).unwrap();

    let now = SystemClock.now();

    let after = ts_from_system_time(SystemTime::now()).unwrap();
    assert!(before <= now && now <= after);
}

mod tracking {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Waker};

    use super::*;

    struct FakeSources {
        wall_micros: Mutex<u64>,
        monotonic: Mutex<Duration>,
    }

    impl FakeSources {
        fn at(wall_micros: u64) -> Arc<Self> {
            Arc::new(Self {
                wall_micros: Mutex::new(wall_micros),
                monotonic: Mutex::new(Duration::ZERO),
            })
        }

        fn set_wall(&self, wall_micros: u64) {
            *self.wall_micros.lock().unwrap() = wall_micros;
        }

        fn pass(&self, by: Duration) {
            *self.monotonic.lock().unwrap() += by;
        }

        fn set_monotonic(&self, monotonic: Duration) {
            *self.monotonic.lock().unwrap() = monotonic;
        }
    }

    impl TimeSources for Arc<FakeSources> {
        fn wall(&self) -> SystemTime {
            UNIX_EPOCH + Duration::from_micros(*self.wall_micros.lock().unwrap())
        }

        fn monotonic(&self) -> Duration {
            *self.monotonic.lock().unwrap()
        }
    }

    const START: u64 = 10_000_000_000;

    fn clock_at_start() -> (Arc<FakeSources>, TrackedClock<Arc<FakeSources>>) {
        let sources = FakeSources::at(START);
        let clock = TrackedClock::new(Arc::clone(&sources));
        (sources, clock)
    }

    fn micros(clock: &TrackedClock<Arc<FakeSources>>) -> i64 {
        clock.read().unix_micros()
    }

    #[test]
    fn the_first_reading_is_the_wall_clock() {
        let (_sources, clock) = clock_at_start();

        assert_eq!(micros(&clock), 10_000_000_000);
    }

    #[test]
    fn readings_follow_a_wall_clock_that_runs_with_the_monotonic_one() {
        let (sources, clock) = clock_at_start();
        micros(&clock);

        sources.pass(Duration::from_secs(5));
        sources.set_wall(START + 5_000_000);

        assert_eq!(micros(&clock), 10_005_000_000);
    }

    #[test]
    fn the_monotonic_reading_ignores_a_wall_clock_stepped_forward() {
        let (sources, clock) = clock_at_start();
        micros(&clock);
        let before = clock.monotonic();

        sources.pass(Duration::from_micros(1));
        sources.set_wall(START + 3_600_000_000);
        let after = clock.monotonic();

        assert_eq!(
            (before, after, micros(&clock)),
            (
                Duration::ZERO,
                Duration::from_micros(1),
                10_000_000_000 + 3_600_000_000
            )
        );
    }

    #[test]
    fn a_wall_clock_stepped_back_does_not_set_the_reading_back() {
        let (sources, clock) = clock_at_start();
        micros(&clock);

        sources.pass(Duration::from_secs(2));
        sources.set_wall(START - 3_600_000_000);

        assert_eq!(micros(&clock), 10_002_000_000);
    }

    #[test]
    fn a_wall_clock_that_stands_still_does_not_hold_the_reading_back() {
        let (sources, clock) = clock_at_start();
        micros(&clock);

        sources.pass(Duration::from_secs(3));

        assert_eq!(micros(&clock), 10_003_000_000);
    }

    #[test]
    fn a_wall_clock_stepped_forward_is_followed() {
        let (sources, clock) = clock_at_start();
        micros(&clock);

        sources.pass(Duration::from_secs(2));
        sources.set_wall(START + 3_600_000_000);

        assert_eq!(micros(&clock), 13_600_000_000);
    }

    #[test]
    fn readings_follow_the_wall_clock_again_once_it_passes_them() {
        let (sources, clock) = clock_at_start();
        micros(&clock);
        sources.pass(Duration::from_secs(2));
        sources.set_wall(START - 3_600_000_000);
        assert_eq!(micros(&clock), 10_002_000_000);

        sources.pass(Duration::from_secs(1));
        sources.set_wall(START + 10_000_000);

        assert_eq!(micros(&clock), 10_010_000_000);
    }

    #[test]
    fn readings_never_go_back_across_wall_steps() {
        let (sources, clock) = clock_at_start();
        let mut last = micros(&clock);

        for wall in [START - 5_000_000, START + 9_000_000, START - 1] {
            sources.pass(Duration::from_millis(100));
            sources.set_wall(wall);
            let reading = micros(&clock);
            assert!(reading > last, "{reading} is not after {last}");
            last = reading;
        }
    }

    #[test]
    fn a_reading_whose_monotonic_sample_was_taken_before_a_later_one_does_not_set_the_clock_back() {
        let (sources, clock) = clock_at_start();
        sources.set_monotonic(Duration::from_micros(150));
        assert_eq!(micros(&clock), 10_000_000_000);

        sources.set_monotonic(Duration::from_micros(100));
        assert_eq!(micros(&clock), 10_000_000_000);

        sources.set_monotonic(Duration::from_micros(160));
        assert_eq!(micros(&clock), 10_000_000_010);
    }

    #[test]
    fn the_wall_reading_follows_a_wall_clock_stepped_back() {
        let (sources, clock) = clock_at_start();
        micros(&clock);
        sources.pass(Duration::from_secs(2));
        sources.set_wall(START - 3_600_000_000);

        assert_eq!(clock.wall().unix_micros(), 6_400_000_000);
        assert_eq!(micros(&clock), 10_002_000_000);
    }

    #[test]
    fn the_wall_reading_follows_a_wall_clock_stepped_forward() {
        let (sources, clock) = clock_at_start();
        micros(&clock);
        sources.pass(Duration::from_secs(2));
        sources.set_wall(START + 3_600_000_000);

        assert_eq!(clock.wall().unix_micros(), 13_600_000_000);
    }

    #[test]
    fn the_wall_reading_does_not_move_the_floor_of_the_readings() {
        let (sources, clock) = clock_at_start();
        micros(&clock);
        sources.pass(Duration::from_secs(2));
        sources.set_wall(START + 3_600_000_000);
        clock.wall();
        sources.set_wall(START);

        assert_eq!(micros(&clock), 10_002_000_000);
    }

    fn poll_once(sleep: &mut Sleep<'_>) -> Poll<()> {
        Pin::new(sleep).poll(&mut Context::from_waker(Waker::noop()))
    }

    #[tokio::test(start_paused = true)]
    async fn a_wall_clock_stepped_back_does_not_lengthen_a_sleep() {
        let (sources, clock) = clock_at_start();
        let until = ts(10_001_000_000);
        micros(&clock);
        sources.pass(Duration::from_millis(500));
        sources.set_wall(START - 3_600_000_000);

        let mut sleeper = clock.sleep_until(until);
        assert_eq!(poll_once(&mut sleeper), Poll::Pending);
        tokio::time::advance(Duration::from_millis(500)).await;

        assert_eq!(poll_once(&mut sleeper), Poll::Ready(()));
    }
}

mod sleeping {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};

    use super::*;

    struct CountingWaker {
        wakes: AtomicUsize,
    }

    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.wakes.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct RecordingWaker {
        name: &'static str,
        order: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Wake for RecordingWaker {
        fn wake(self: Arc<Self>) {
            self.order.lock().unwrap().push(self.name);
        }
    }

    fn counting() -> (Arc<CountingWaker>, Waker) {
        let counter = Arc::new(CountingWaker {
            wakes: AtomicUsize::new(0),
        });
        let waker = Waker::from(Arc::clone(&counter));
        (counter, waker)
    }

    fn recording(name: &'static str, order: &Arc<Mutex<Vec<&'static str>>>) -> Waker {
        Waker::from(Arc::new(RecordingWaker {
            name,
            order: Arc::clone(order),
        }))
    }

    fn poll_once(sleep: &mut Sleep<'_>, waker: &Waker) -> Poll<()> {
        Pin::new(sleep).poll(&mut Context::from_waker(waker))
    }

    #[test]
    fn a_manual_sleeper_whose_instant_has_passed_completes_at_once() {
        let clock = ManualClock::new(ts(1_000));
        let (_counter, waker) = counting();

        let mut sleeper = clock.sleep_until(ts(1_000));
        let mut earlier = clock.sleep_until(ts(10));

        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Ready(()));
        assert_eq!(poll_once(&mut earlier, &waker), Poll::Ready(()));
    }

    #[test]
    fn a_manual_sleeper_waits_for_the_clock_to_reach_its_instant() {
        let clock = ManualClock::new(ts(1_000));
        let (counter, waker) = counting();
        let mut sleeper = clock.sleep_until(ts(1_500));

        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);
        clock.advance(Duration::from_micros(499)).unwrap();
        assert_eq!(counter.wakes.load(Ordering::SeqCst), 0);
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);

        clock.advance(Duration::from_micros(1)).unwrap();

        assert_eq!(counter.wakes.load(Ordering::SeqCst), 1);
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Ready(()));
    }

    #[test]
    fn a_manual_sleeper_is_woken_by_a_set_that_reaches_its_instant() {
        let clock = ManualClock::new(ts(1_000));
        let (counter, waker) = counting();
        let mut sleeper = clock.sleep_until(ts(1_500));
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);

        clock.set(ts(9_000)).unwrap();

        assert_eq!(counter.wakes.load(Ordering::SeqCst), 1);
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Ready(()));
    }

    #[test]
    fn an_advance_that_passes_one_of_two_sleepers_wakes_only_that_one() {
        let clock = ManualClock::new(ts(0));
        let (near_counter, near_waker) = counting();
        let (far_counter, far_waker) = counting();
        let mut near = clock.sleep_until(ts(100));
        let mut far = clock.sleep_until(ts(300));
        assert_eq!(poll_once(&mut near, &near_waker), Poll::Pending);
        assert_eq!(poll_once(&mut far, &far_waker), Poll::Pending);

        clock.advance(Duration::from_micros(200)).unwrap();

        assert_eq!(near_counter.wakes.load(Ordering::SeqCst), 1);
        assert_eq!(far_counter.wakes.load(Ordering::SeqCst), 0);
        assert_eq!(poll_once(&mut near, &near_waker), Poll::Ready(()));
        assert_eq!(poll_once(&mut far, &far_waker), Poll::Pending);

        clock.advance(Duration::from_micros(100)).unwrap();

        assert_eq!(far_counter.wakes.load(Ordering::SeqCst), 1);
        assert_eq!(poll_once(&mut far, &far_waker), Poll::Ready(()));
    }

    #[test]
    fn an_advance_wakes_the_sleepers_it_passes_in_the_order_of_their_instants() {
        let clock = ManualClock::new(ts(0));
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut last = clock.sleep_until(ts(300));
        let mut first = clock.sleep_until(ts(100));
        let mut middle = clock.sleep_until(ts(200));
        assert_eq!(
            poll_once(&mut last, &recording("last", &order)),
            Poll::Pending
        );
        assert_eq!(
            poll_once(&mut first, &recording("first", &order)),
            Poll::Pending
        );
        assert_eq!(
            poll_once(&mut middle, &recording("middle", &order)),
            Poll::Pending
        );

        clock.advance(Duration::from_micros(500)).unwrap();

        assert_eq!(*order.lock().unwrap(), vec!["first", "middle", "last"]);
    }

    #[test]
    fn two_sleepers_of_one_instant_are_both_woken() {
        let clock = ManualClock::new(ts(0));
        let (a_counter, a_waker) = counting();
        let (b_counter, b_waker) = counting();
        let mut a = clock.sleep_until(ts(100));
        let mut b = clock.sleep_until(ts(100));
        assert_eq!(poll_once(&mut a, &a_waker), Poll::Pending);
        assert_eq!(poll_once(&mut b, &b_waker), Poll::Pending);

        clock.advance(Duration::from_micros(100)).unwrap();

        assert_eq!(a_counter.wakes.load(Ordering::SeqCst), 1);
        assert_eq!(b_counter.wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_dropped_manual_sleeper_is_never_woken() {
        let clock = ManualClock::new(ts(0));
        let (counter, waker) = counting();
        let mut sleeper = clock.sleep_until(ts(100));
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);
        drop(sleeper);

        clock.advance(Duration::from_micros(100)).unwrap();

        assert_eq!(counter.wakes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_manual_sleeper_polled_again_with_a_new_waker_wakes_the_new_one_only() {
        let clock = ManualClock::new(ts(0));
        let (old_counter, old_waker) = counting();
        let (new_counter, new_waker) = counting();
        let mut sleeper = clock.sleep_until(ts(100));
        assert_eq!(poll_once(&mut sleeper, &old_waker), Poll::Pending);
        assert_eq!(poll_once(&mut sleeper, &new_waker), Poll::Pending);

        clock.advance(Duration::from_micros(100)).unwrap();

        assert_eq!(old_counter.wakes.load(Ordering::SeqCst), 0);
        assert_eq!(new_counter.wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_manual_sleeper_does_not_complete_by_the_passing_of_real_time() {
        let clock = ManualClock::new(ts(0));
        let (_counter, waker) = counting();
        let mut sleeper = clock.sleep_until(ts(1));

        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);
    }

    #[tokio::test(start_paused = true)]
    async fn the_system_clock_sleeps_to_an_instant_ahead_on_the_runtimes_timer() {
        let (counter, waker) = counting();
        let until = ts(SystemClock.now().unix_micros() + 3_600_000_000);
        let mut sleeper = SystemClock.sleep_until(until);
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);

        tokio::time::advance(Duration::from_secs(3_601)).await;

        assert_eq!(counter.wakes.load(Ordering::SeqCst), 1);
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Ready(()));
    }

    #[tokio::test(start_paused = true)]
    async fn the_system_clock_does_not_sleep_to_an_instant_not_ahead() {
        let (_counter, waker) = counting();
        let at = SystemClock.now();
        let mut at_the_epoch = SystemClock.sleep_until(Ts::UNIX_EPOCH);
        let mut now = SystemClock.sleep_until(at);

        assert_eq!(poll_once(&mut at_the_epoch, &waker), Poll::Ready(()));
        assert_eq!(poll_once(&mut now, &waker), Poll::Ready(()));
    }

    #[test]
    fn a_manual_clock_counts_the_sleepers_that_wait_on_it() {
        let clock = ManualClock::new(ts(0));
        let (_counter, waker) = counting();
        let mut first = clock.sleep_until(ts(100));
        let mut second = clock.sleep_until(ts(200));
        assert_eq!(
            clock.sleepers(),
            0,
            "a sleeper not polled yet waits on nothing"
        );

        assert_eq!(poll_once(&mut first, &waker), Poll::Pending);
        assert_eq!(poll_once(&mut second, &waker), Poll::Pending);
        assert_eq!(clock.sleepers(), 2);
        clock.advance(Duration::from_micros(100)).unwrap();
        assert_eq!(clock.sleepers(), 1);
        drop(second);

        assert_eq!(clock.sleepers(), 0);
    }

    #[test]
    fn a_woken_sleeper_that_is_polled_again_leaves_nothing_registered() {
        let clock = ManualClock::new(ts(0));
        let (_counter, waker) = counting();
        let mut sleeper = clock.sleep_until(ts(100));
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);
        clock.advance(Duration::from_micros(100)).unwrap();

        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Ready(()));

        assert_eq!(clock.sleepers(), 0);
    }

    #[test]
    fn a_set_wakes_the_sleepers_it_reaches_in_the_order_of_their_instants() {
        let clock = ManualClock::new(ts(0));
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut last = clock.sleep_until(ts(300));
        let mut first = clock.sleep_until(ts(100));
        let mut beyond = clock.sleep_until(ts(900));
        assert_eq!(
            poll_once(&mut last, &recording("last", &order)),
            Poll::Pending
        );
        assert_eq!(
            poll_once(&mut first, &recording("first", &order)),
            Poll::Pending
        );
        assert_eq!(
            poll_once(&mut beyond, &recording("beyond", &order)),
            Poll::Pending
        );

        clock.set(ts(300)).unwrap();

        assert_eq!(*order.lock().unwrap(), vec!["first", "last"]);
        assert_eq!(clock.sleepers(), 1);
    }

    #[test]
    fn a_sleeper_is_made_through_the_clock_port() {
        let manual = Arc::new(ManualClock::new(ts(1_000)));
        let port: Arc<dyn Clock> = Arc::<ManualClock>::clone(&manual);
        let (_counter, waker) = counting();

        let mut sleeper = port.sleep_until(ts(1_010));
        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Pending);
        manual.advance(Duration::from_micros(10)).unwrap();

        assert_eq!(poll_once(&mut sleeper, &waker), Poll::Ready(()));
    }
}

/// The largest instant Backend time holds.
const LAST_MICROS: i64 = i64::MAX;

const LOCAL_START_MICROS: i64 = 1_800_000_000_000_000;

#[test]
fn an_instant_after_a_duration_counts_its_whole_microseconds() {
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::from_millis(1500)),
        Some(ts(LOCAL_START_MICROS + 1_500_000))
    );
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::from_nanos(1999)),
        Some(ts(LOCAL_START_MICROS + 1)),
        "a fraction of a microsecond is not time the Backend can hold"
    );
}

#[test]
fn an_instant_after_no_time_at_all_is_the_instant_itself() {
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::ZERO),
        Some(ts(LOCAL_START_MICROS))
    );
}

#[test]
fn an_instant_beyond_the_backend_time_range_is_no_instant() {
    assert_eq!(
        instant_after(ts(LAST_MICROS), Duration::from_micros(1)),
        None
    );
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::from_secs(u64::MAX)),
        None,
        "a duration whose microseconds no instant can hold reaches beyond the range too"
    );
}

#[test]
fn a_wait_on_a_clock_ends_when_the_clock_reaches_its_instant() {
    let clock = Arc::new(ManualClock::new(ts(LOCAL_START_MICROS)));
    let one_microsecond = Duration::from_micros(1);
    let after = Duration::from_secs(5);
    let waiting = wait_on(&*clock, after);
    let mut waiting = std::pin::pin!(waiting);
    let mut polled_by = Context::from_waker(Waker::noop());

    let started = waiting.as_mut().poll(&mut polled_by);
    clock
        .advance(after.checked_sub(one_microsecond).unwrap())
        .unwrap();
    let a_microsecond_short = waiting.as_mut().poll(&mut polled_by);
    clock.advance(one_microsecond).unwrap();
    let at_the_instant = waiting.as_mut().poll(&mut polled_by);

    assert_eq!(
        (started, a_microsecond_short, at_the_instant),
        (Poll::Pending, Poll::Pending, Poll::Ready(()))
    );
}

#[test]
fn a_wait_that_would_end_past_the_largest_time_never_ends() {
    let clock = Arc::new(ManualClock::new(ts(i64::MAX - 1)));
    let waiting = wait_on(&*clock, Duration::from_secs(1));
    let mut waiting = std::pin::pin!(waiting);
    let mut polled_by = Context::from_waker(Waker::noop());

    let first = waiting.as_mut().poll(&mut polled_by);
    clock.advance(Duration::from_micros(1)).unwrap();
    let after_the_clock_moved = waiting.as_mut().poll(&mut polled_by);

    assert_eq!(
        (first, after_the_clock_moved),
        (Poll::Pending, Poll::Pending)
    );
}
