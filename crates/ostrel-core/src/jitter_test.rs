use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::num::NonZeroU64;
use std::task::Poll;
use std::time::Duration;

use ostrel_proto::identifiers::Ts;

use super::*;

/// The interval the waits of these tests are drawn around.
const INTERVAL: Duration = Duration::from_secs(10);
/// A fifth less than `INTERVAL`, the shortest wait its jitter holds.
const SHORTEST: Duration = Duration::from_secs(8);
/// A fifth more than `INTERVAL`, the longest wait its jitter holds.
const LONGEST: Duration = Duration::from_secs(12);

/// A draw that always answers the shortest wait the jitter holds.
fn shortest() -> IntervalJitter<'static> {
    IntervalJitter { below: &|_bound| 0 }
}

/// A draw that always answers the longest wait the jitter holds.
fn longest() -> IntervalJitter<'static> {
    IntervalJitter {
        below: &|bound| bound.get() - 1,
    }
}

#[test]
fn the_shortest_wait_of_a_jittered_interval_is_a_fifth_less_than_it() {
    assert_eq!(jittered(INTERVAL, &shortest()), SHORTEST);
}

#[test]
fn the_longest_wait_of_a_jittered_interval_is_a_fifth_more_than_it() {
    assert_eq!(jittered(INTERVAL, &longest()), LONGEST);
}

#[test]
fn a_draw_at_the_bound_wraps_to_the_shortest_wait() {
    let at_the_bound = IntervalJitter {
        below: &|bound| bound.get(),
    };

    assert_eq!(
        jittered(INTERVAL, &at_the_bound),
        SHORTEST,
        "no draw moves a wait outside the jitter"
    );
}

#[test]
fn a_draw_beyond_the_bound_wraps_into_the_jitter() {
    let beyond_the_bound = IntervalJitter {
        below: &|bound| bound.get() + 7,
    };

    assert_eq!(
        jittered(INTERVAL, &beyond_the_bound),
        SHORTEST + Duration::from_micros(7)
    );
}

#[test]
fn every_wait_the_uniform_jitter_draws_stays_within_a_fifth_of_the_interval() {
    let waits: Vec<Duration> = (0..1000)
        .map(|_| jittered(INTERVAL, &IntervalJitter::UNIFORM))
        .collect();

    assert!(
        waits.iter().all(|wait| (SHORTEST..=LONGEST).contains(wait)),
        "{waits:?}"
    );
}

#[test]
fn every_wait_is_drawn_afresh_so_two_loops_drift_apart() {
    let drawn = AtomicU64::new(0);
    let counting = IntervalJitter {
        below: &|_bound| {
            drawn.fetch_add(1, Ordering::SeqCst)
        },
    };

    let waits: Vec<Duration> = (0..3).map(|_| jittered(INTERVAL, &counting)).collect();

    assert_eq!(
        waits,
        vec![
            SHORTEST,
            SHORTEST + Duration::from_micros(1),
            SHORTEST + Duration::from_micros(2),
        ]
    );
    assert_eq!(drawn.load(Ordering::SeqCst), 3, "one draw per wait");
}

#[test]
fn the_jitter_of_an_interval_is_drawn_over_every_microsecond_it_holds() {
    let bounds = Mutex::new(None);
    let recording = IntervalJitter {
        below: &|bound| {
            *bounds.lock().unwrap() = Some(bound);
            0
        },
    };

    let _wait = jittered(INTERVAL, &recording);

    assert_eq!(
        *bounds.lock().unwrap(),
        NonZeroU64::new(4_000_001),
        "two fifths of ten seconds in microseconds, and the wait at the interval itself"
    );
}

#[test]
fn an_interval_of_no_time_waits_no_time() {
    assert_eq!(
        jittered(Duration::ZERO, &IntervalJitter::UNIFORM),
        Duration::ZERO
    );
}

#[test]
fn an_interval_no_jitter_fits_around_waits_the_longest_time_a_wait_can() {
    assert_eq!(
        jittered(Duration::MAX, &shortest()),
        Duration::from_micros(u64::MAX),
        "a wait saturates rather than wrapping into a short one"
    );
}

#[tokio::test]
async fn a_wait_waits_on_the_clock_until_the_jittered_interval_from_its_reading() {
    let clock = ostrel_backend::ManualClock::new(Ts::try_from(1_000_000).unwrap());
    let jitter = shortest();
    let mut wait = std::pin::pin!(wait_a_jittered(&clock, INTERVAL, &jitter));

    assert_eq!(futures_poll(&mut wait), Poll::Pending);
    assert_eq!(clock.sleepers(), 1);
    clock
        .advance(SHORTEST.checked_sub(Duration::from_micros(1)).unwrap())
        .unwrap();
    assert_eq!(futures_poll(&mut wait), Poll::Pending);
    clock.advance(Duration::from_micros(1)).unwrap();
    assert_eq!(futures_poll(&mut wait), Poll::Ready(()));
}

#[tokio::test]
async fn a_wait_that_would_end_past_the_largest_time_never_ends() {
    let clock = ostrel_backend::ManualClock::new(Ts::try_from(i64::MAX).unwrap());
    let jitter = shortest();
    let mut wait = std::pin::pin!(wait_a_jittered(&clock, INTERVAL, &jitter));

    assert_eq!(futures_poll(&mut wait), Poll::Pending);
    assert_eq!(clock.sleepers(), 0, "no instant to wait for exists");
}

fn futures_poll(wait: &mut std::pin::Pin<&mut impl Future<Output = ()>>) -> Poll<()> {
    wait.as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}
