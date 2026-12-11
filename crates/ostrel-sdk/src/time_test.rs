use super::*;

use std::pin::pin;
use std::task::{Context, Poll, Waker};

use crate::manual_time::ManualTime;

const WAIT: Wait = Wait::named("sdk-test-wait");

fn is_ready<F: Future>(future: &mut Pin<&mut F>) -> bool {
    matches!(
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(_)
    )
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

#[test]
fn a_moment_adds_a_duration_and_refuses_one_no_moment_is_far_enough_ahead_for() {
    let start = Moment::START;
    assert_eq!(
        start.checked_add(secs(3)),
        Some(Moment::after_start(secs(3)))
    );
    assert_eq!(start + secs(3), Moment::after_start(secs(3)));
}

#[test]
fn a_moment_goes_no_further_than_the_horizon_of_u64_microseconds() {
    let horizon = Duration::from_micros(u64::MAX);
    assert_eq!(
        Moment::START.checked_add(horizon),
        Some(Moment::after_start(horizon))
    );
    assert_eq!(
        Moment::START.checked_add(horizon + Duration::from_micros(1)),
        None
    );
    assert_eq!(Moment::START.checked_add(Duration::MAX), None);
    assert_eq!(
        Moment::START + Duration::MAX,
        Moment::after_start(horizon),
        "an addition that no moment reaches stops at the horizon"
    );
}

#[test]
fn the_duration_since_a_moment_is_zero_for_a_moment_that_is_not_earlier() {
    let early = Moment::after_start(secs(2));
    let late = Moment::after_start(secs(5));
    assert_eq!(late.saturating_duration_since(early), secs(3));
    assert_eq!(early.saturating_duration_since(late), Duration::ZERO);
    assert_eq!(late.saturating_duration_since(late), Duration::ZERO);
    assert_eq!(late.since_start(), secs(5));
}

#[tokio::test(start_paused = true)]
async fn the_runtime_time_counts_what_the_paused_runtime_clock_counts() {
    let time = Time::runtime();
    let before = time.now();
    tokio::time::advance(secs(7)).await;
    assert_eq!(time.now().saturating_duration_since(before), secs(7));
}

#[tokio::test(start_paused = true)]
async fn a_runtime_wait_ends_exactly_when_the_runtime_clock_reaches_its_moment() {
    let time = Time::runtime();
    let mut sleep = time.sleep(WAIT, secs(10));
    let mut sleep = pin!(sleep.as_mut());
    assert!(!is_ready(&mut sleep));
    tokio::time::advance(secs(10).saturating_sub(Duration::from_nanos(1))).await;
    assert!(!is_ready(&mut sleep));
    tokio::time::advance(Duration::from_nanos(1)).await;
    assert!(is_ready(&mut sleep));
}

#[tokio::test(start_paused = true)]
async fn a_wait_for_no_time_ends_at_once() {
    let time = Time::runtime();
    let mut sleep = time.sleep(WAIT, Duration::ZERO);
    let mut sleep = pin!(sleep.as_mut());
    assert!(is_ready(&mut sleep));
}

#[test]
fn the_wall_time_is_the_given_reading_and_else_the_one_of_the_source() {
    let manual = ManualTime::new();
    let given = SystemTime::UNIX_EPOCH + secs(42);
    assert_eq!(
        manual.time().wall(),
        SystemTime::UNIX_EPOCH + secs(1_800_000_000)
    );
    let overridden = manual.time().with_wall(move || given);
    assert_eq!(overridden.wall(), given);
    assert!(overridden.given_wall().is_some());
    assert!(manual.time().given_wall().is_none());
}

#[tokio::test]
async fn a_timeout_gives_up_exactly_when_its_limit_has_been_reached_and_not_before() {
    let manual = ManualTime::new();
    let time = manual.time();
    let waiting = time.timeout(WAIT, secs(5), std::future::pending::<()>());
    let mut waiting = pin!(waiting);
    assert!(!is_ready(&mut waiting));
    assert_eq!(manual.asleep(WAIT), 1);
    manual.advance(secs(5).saturating_sub(Duration::from_nanos(1)));
    assert!(!is_ready(&mut waiting));
    manual.advance(Duration::from_nanos(1));
    assert_eq!(waiting.as_mut().await, Err(Elapsed));
}

#[tokio::test]
async fn a_timeout_answers_with_what_it_bounded_when_that_is_ready_at_the_limit_too() {
    let manual = ManualTime::new();
    let time = manual.time();
    manual.advance(secs(9));
    let answered = time
        .timeout(WAIT, Duration::ZERO, std::future::ready(7))
        .await;
    assert_eq!(answered, Ok(7));
}

#[tokio::test]
async fn an_interval_ticks_at_its_first_moment_and_then_a_period_after_each_tick() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut interval = time.interval_at(WAIT, time.now() + secs(10), secs(10));
    {
        let tick = interval.tick();
        let mut tick = pin!(tick);
        assert!(!is_ready(&mut tick));
        manual.advance(secs(9));
        assert!(!is_ready(&mut tick));
        manual.advance(secs(1));
        tick.as_mut().await;
    }
    let tick = interval.tick();
    let mut tick = pin!(tick);
    assert!(!is_ready(&mut tick));
    assert_eq!(manual.due(WAIT), vec![Moment::after_start(secs(20))]);
    manual.advance(secs(10));
    tick.as_mut().await;
}

#[tokio::test]
async fn an_interval_that_is_late_ticks_once_and_waits_a_whole_period_after_it() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut interval = time.interval_at(WAIT, time.now() + secs(10), secs(10));
    manual.advance(secs(35));
    interval.tick().await;
    let tick = interval.tick();
    let mut tick = pin!(tick);
    assert!(!is_ready(&mut tick));
    assert_eq!(manual.due(WAIT), vec![Moment::after_start(secs(45))]);
}

#[tokio::test]
async fn resetting_an_interval_makes_its_next_tick_a_whole_period_from_now() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut interval = time.interval_at(WAIT, time.now() + secs(10), secs(10));
    manual.advance(secs(4));
    interval.reset();
    let tick = interval.tick();
    let mut tick = pin!(tick);
    assert!(!is_ready(&mut tick));
    assert_eq!(manual.due(WAIT), vec![Moment::after_start(secs(14))]);
}

#[tokio::test]
async fn an_interval_that_is_dropped_before_its_tick_keeps_its_next_moment() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut interval = time.interval_at(WAIT, time.now() + secs(10), secs(10));
    {
        let tick = interval.tick();
        let mut tick = pin!(tick);
        assert!(!is_ready(&mut tick));
    }
    manual.advance(secs(10));
    interval.tick().await;
}

#[tokio::test]
async fn an_interval_woken_within_the_skew_a_runtime_allows_keeps_its_schedule_and_does_not_drift()
{
    let manual = ManualTime::new();
    let time = manual.time();
    let mut interval = time.interval_at(WAIT, time.now() + secs(10), secs(10));
    manual.advance(secs(10) + Duration::from_millis(5));
    interval.tick().await;
    let tick = interval.tick();
    let mut tick = pin!(tick);
    assert!(!is_ready(&mut tick));

    assert_eq!(
        manual.due(WAIT),
        vec![Moment::START + secs(20)],
        "a tick woken 5 ms late is followed by the tick a period after the one that was due"
    );
}

#[tokio::test]
async fn an_interval_woken_later_than_the_skew_waits_a_whole_period_from_the_late_wake() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut interval = time.interval_at(WAIT, time.now() + secs(10), secs(10));
    manual.advance(secs(10) + Duration::from_millis(5) + Duration::from_nanos(1));
    interval.tick().await;
    let tick = interval.tick();
    let mut tick = pin!(tick);
    assert!(!is_ready(&mut tick));

    assert_eq!(
        manual.due(WAIT),
        vec![Moment::START + secs(20) + Duration::from_millis(5) + Duration::from_nanos(1)]
    );
}

#[tokio::test(start_paused = true)]
async fn an_interval_on_the_runtime_clock_woken_a_little_late_ticks_again_a_period_after_the_due_moment()
 {
    let time = Time::runtime();
    let mut interval = time.interval_at(WAIT, time.now() + secs(10), secs(10));
    tokio::time::advance(secs(10) + Duration::from_millis(3)).await;
    interval.tick().await;

    tokio::time::advance(secs(10).saturating_sub(Duration::from_millis(3))).await;

    let tick = interval.tick();
    let mut tick = pin!(tick);
    assert!(
        is_ready(&mut tick),
        "the second tick is due at twenty seconds"
    );
}
