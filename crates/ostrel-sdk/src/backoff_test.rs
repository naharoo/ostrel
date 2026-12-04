use std::sync::Mutex;

use proptest::prelude::*;

use super::*;

fn failures(count: u32) -> NonZeroU32 {
    NonZeroU32::new(count).expect("the test's own failure count is not zero")
}

/// A backoff whose draw answers the window it was given, so a test reads the window itself.
fn whole_window() -> ReconnectBackoff {
    ReconnectBackoff::drawn_by(Arc::new(|window| window))
}

/// A backoff whose draw answers nothing, as full jitter may.
fn no_wait() -> ReconnectBackoff {
    ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO))
}

#[test]
fn the_first_wait_is_drawn_below_a_tenth_of_a_second() {
    assert_eq!(
        whole_window().after(failures(1)),
        Duration::from_millis(100)
    );
}

#[test]
fn each_failure_doubles_the_window_the_wait_is_drawn_below() {
    let backoff = whole_window();

    assert_eq!(backoff.after(failures(2)), Duration::from_millis(200));
    assert_eq!(backoff.after(failures(3)), Duration::from_millis(400));
    assert_eq!(backoff.after(failures(4)), Duration::from_millis(800));
    assert_eq!(backoff.after(failures(5)), Duration::from_millis(1600));
}

#[test]
fn the_window_never_grows_past_ten_seconds() {
    let backoff = whole_window();

    assert_eq!(backoff.after(failures(7)), Duration::from_millis(6400));
    assert_eq!(backoff.after(failures(8)), Duration::from_secs(10));
    assert_eq!(backoff.after(failures(9)), Duration::from_secs(10));
}

#[test]
fn a_window_that_would_overflow_is_the_largest_one() {
    assert_eq!(
        whole_window().after(failures(u32::MAX)),
        Duration::from_secs(10)
    );
}

#[test]
fn full_jitter_may_draw_no_wait_at_all() {
    assert_eq!(no_wait().after(failures(4)), Duration::ZERO);
}

#[test]
fn a_draw_that_answers_more_than_its_window_is_bounded_by_it() {
    let beyond = ReconnectBackoff::drawn_by(Arc::new(|window| window + Duration::from_secs(60)));

    assert_eq!(beyond.after(failures(1)), Duration::from_millis(100));
    assert_eq!(beyond.after(failures(20)), Duration::from_secs(10));
}

#[test]
fn every_wait_is_drawn_below_the_window_of_its_failure() {
    let windows = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&windows);
    let backoff = ReconnectBackoff::drawn_by(Arc::new(move |window| {
        seen.lock().expect("the test's own windows").push(window);
        window / 2
    }));

    for count in 1..=5 {
        backoff.after(failures(count));
    }

    assert_eq!(
        *windows.lock().expect("the test's own windows"),
        vec![
            Duration::from_millis(100),
            Duration::from_millis(200),
            Duration::from_millis(400),
            Duration::from_millis(800),
            Duration::from_millis(1600),
        ]
    );
}

#[test]
fn the_uniform_draw_answers_a_wait_inside_the_window_it_is_given() {
    let backoff = ReconnectBackoff::uniform();

    for count in 1..=12 {
        let wait = backoff.after(failures(count));
        assert!(
            wait <= ReconnectBackoff::MAX_WINDOW,
            "failure {count} waited {wait:?}"
        );
    }
}

proptest! {
    #[test]
    fn a_wait_is_never_longer_than_the_doubling_window_nor_than_the_bound(count in 1_u32..=u32::MAX) {
        let wait = ReconnectBackoff::uniform().after(failures(count));
        let doubling = ReconnectBackoff::FIRST_WINDOW
            .checked_mul(2_u32.saturating_pow(count - 1))
            .unwrap_or(ReconnectBackoff::MAX_WINDOW);

        prop_assert!(wait <= ReconnectBackoff::MAX_WINDOW);
        prop_assert!(wait <= doubling.max(ReconnectBackoff::FIRST_WINDOW));
    }

    #[test]
    fn a_window_grows_with_every_failure_until_it_is_the_bound(count in 1_u32..40) {
        let windows = whole_window();
        let earlier = windows.after(failures(count));
        let later = windows.after(failures(count + 1));

        prop_assert!(earlier <= later);
        prop_assert!(later <= ReconnectBackoff::MAX_WINDOW);
    }
}
