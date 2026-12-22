use super::*;

#[test]
fn every_type_a_scan_reads_has_its_command() {
    for (kind, command, trailing) in [
        ("string", "GET", &[][..]),
        ("hash", "HGETALL", &[][..]),
        ("list", "LRANGE", &["0", "-1"][..]),
        ("set", "SMEMBERS", &[][..]),
        ("zset", "ZRANGE", &["0", "-1", "WITHSCORES"][..]),
        ("stream", "XRANGE", &["-", "+"][..]),
    ] {
        assert_eq!(
            KeyRead::of(kind),
            KeyRead::Command(command, trailing),
            "{kind}"
        );
    }
}

#[test]
fn a_key_that_expired_between_the_listing_and_the_read_is_skipped_not_refused() {
    assert_eq!(KeyRead::of("none"), KeyRead::Vanished);
}

#[test]
fn a_type_the_scan_cannot_read_is_refused_by_name() {
    assert_eq!(KeyRead::of("ReJSON-RL"), KeyRead::Unreadable);
}

#[test]
fn a_line_is_an_entry_id_when_it_is_milliseconds_a_dash_and_a_sequence() {
    assert!(is_entry_id("1700000000000-0"));
    assert!(is_entry_id("1-12"));
    for no in [
        "",
        "-",
        "1-",
        "-1",
        "seq",
        "1-2-3",
        "1700000000000-a",
        "1700000000000",
    ] {
        assert!(!is_entry_id(no), "{no:?}");
    }
}

#[test]
fn the_url_of_a_user_puts_its_name_and_password_before_the_address() {
    assert_eq!(
        url_of_user("redis://127.0.0.1:6379", "runner", "pw"),
        "redis://runner:pw@127.0.0.1:6379"
    );
}

#[test]
fn only_ok_is_the_acceptance_of_a_user() {
    assert!(user_accepted("OK\n"));
    assert!(!user_accepted(
        "ERR Error in ACL SETUSER modifier '-script|nothing': Unknown command or category name in ACL\n"
    ));
    assert!(!user_accepted(""));
}
