use std::time::Duration;

use super::*;

#[test]
fn the_defaults_are_what_a_client_has_always_waited() {
    let bounds = Bounds::default();

    assert_eq!(
        (
            bounds.connect,
            bounds.attempt,
            bounds.session_open_start,
            bounds.session_open_cap,
            bounds.max_decoding_message_bytes
        ),
        (
            Duration::from_secs(10),
            Duration::from_secs(10),
            Duration::from_secs(2),
            Duration::from_secs(10),
            32 * 1024 * 1024
        )
    );
}

#[test]
fn each_setting_changes_its_own_bound_and_no_other() {
    let changed = Bounds::default()
        .connect(Duration::from_secs(1))
        .attempt(Duration::from_secs(3))
        .session_open(Duration::from_secs(4), Duration::from_secs(5))
        .max_decoding_message_bytes(7);

    assert_eq!(
        (
            changed.connect,
            changed.attempt,
            changed.session_open_start,
            changed.session_open_cap,
            changed.max_decoding_message_bytes
        ),
        (
            Duration::from_secs(1),
            Duration::from_secs(3),
            Duration::from_secs(4),
            Duration::from_secs(5),
            7
        )
    );
}

#[test]
fn the_defaults_hold() {
    assert_eq!(Bounds::default().check(), Ok(()));
}

#[test]
fn a_bound_of_nothing_is_refused_by_name() {
    let second = Duration::from_secs(1);
    for (bounds, name) in [
        (Bounds::default().connect(Duration::ZERO), "connect"),
        (Bounds::default().attempt(Duration::ZERO), "attempt"),
        (
            Bounds::default().session_open(Duration::ZERO, second),
            "session opening start",
        ),
        (
            Bounds::default().session_open(second, Duration::ZERO),
            "session opening cap",
        ),
        (
            Bounds::default().max_decoding_message_bytes(0),
            "decoding limit",
        ),
    ] {
        assert_eq!(
            bounds.check(),
            Err(BoundsError::Nothing { bound: name }),
            "{name}"
        );
    }
}

#[test]
fn a_first_opening_that_waits_longer_than_its_cap_is_refused_and_one_that_waits_as_long_is_not() {
    let (start, cap) = (Duration::from_secs(5), Duration::from_secs(4));

    assert_eq!(
        Bounds::default().session_open(start, cap).check(),
        Err(BoundsError::OpeningAboveItsCap { start, cap })
    );
    assert_eq!(Bounds::default().session_open(cap, cap).check(), Ok(()));
}
