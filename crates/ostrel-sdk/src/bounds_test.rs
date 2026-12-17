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
