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
