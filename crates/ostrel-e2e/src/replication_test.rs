use super::*;

const REPLICA: &str = "# Replication\r\nrole:slave\r\nmaster_host:172.17.0.2\r\nmaster_port:6379\r\nmaster_link_status:up\r\nslave_repl_offset:42\r\n";
const DETACHED: &str = "# Replication\r\nrole:slave\r\nmaster_host:127.0.0.1\r\nmaster_port:1\r\nmaster_link_status:down\r\n";
const PRIMARY: &str =
    "# Replication\r\nrole:master\r\nconnected_slaves:1\r\nmaster_repl_offset:42\r\n";
const ALONE: &str = "# Replication\r\nrole:master\r\nconnected_slaves:0\r\n";

#[test]
fn a_field_is_the_text_after_its_name_and_colon() {
    assert_eq!(info_field(REPLICA, "master_host"), Some("172.17.0.2"));
    assert_eq!(info_field(REPLICA, "slave_repl_offset"), Some("42"));
}

#[test]
fn a_field_the_report_lacks_is_absent_and_a_name_is_matched_whole() {
    assert_eq!(info_field(REPLICA, "connected_slaves"), None);
    assert_eq!(info_field(REPLICA, "master"), None);
    assert_eq!(info_field(REPLICA, "role:slave"), None);
}

#[test]
fn the_link_is_up_only_when_the_report_says_up() {
    assert!(link_is_up(REPLICA));
    assert!(!link_is_up(DETACHED));
    assert!(!link_is_up(PRIMARY));
    assert!(!link_is_up(""));
}

#[test]
fn the_connected_replicas_are_counted_from_the_report() {
    assert_eq!(connected_replicas(PRIMARY), Some(1));
    assert_eq!(connected_replicas(ALONE), Some(0));
    assert_eq!(connected_replicas(REPLICA), None);
}

#[test]
fn a_primary_is_what_says_role_master() {
    assert!(is_primary(PRIMARY));
    assert!(!is_primary(REPLICA));
    assert!(!is_primary(DETACHED));
    assert!(!is_primary(""));
}

#[test]
fn the_acknowledgement_is_the_number_the_wait_printed_last() {
    assert_eq!(acknowledged("OK\n1\n"), Some(1));
    assert_eq!(acknowledged("OK\n0\n"), Some(0));
    assert_eq!(acknowledged("OK\r\n2\r\n\r\n"), Some(2));
}

#[test]
fn a_wait_that_printed_no_number_acknowledged_nothing_known() {
    assert_eq!(acknowledged(""), None);
    assert_eq!(acknowledged("OK\n"), None);
    assert_eq!(acknowledged("OK\n(error) ERR\n"), None);
}
