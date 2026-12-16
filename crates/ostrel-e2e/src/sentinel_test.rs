use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use super::{
    MASTER_NAME, config, failover_began, master_field, names_a_working_cluster, primary_address,
};

fn address(last: u8, port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(172, 17, 0, last)), port)
}

fn master(replicas: &str, others: &str, flags: &str) -> String {
    format!(
        "name\n{MASTER_NAME}\nip\n172.17.0.2\nport\n6379\nflags\n{flags}\nnum-slaves\n{replicas}\nnum-other-sentinels\n{others}\nquorum\n2\n"
    )
}

#[test]
fn the_primary_a_sentinel_names_is_the_address_it_prints_on_two_lines() {
    assert_eq!(
        primary_address("172.17.0.3\n6379\n"),
        Some(address(3, 6379))
    );
}

#[test]
fn a_sentinel_that_names_no_primary_or_a_name_that_is_no_address_gives_none() {
    for printed in [
        "",
        "(nil)\n",
        "172.17.0.3\n",
        "172.17.0.3\nsix\n",
        "host\n6379\n",
    ] {
        assert_eq!(primary_address(printed), None, "{printed:?}");
    }
}

#[test]
fn a_field_of_what_a_sentinel_knows_of_its_primary_is_the_line_after_its_name() {
    let printed = master("1", "2", "master");

    assert_eq!(master_field(&printed, "num-slaves"), Some("1"));
    assert_eq!(master_field(&printed, "flags"), Some("master"));
    assert_eq!(master_field(&printed, "quorum"), Some("2"));
    assert_eq!(master_field(&printed, "nothing"), None);
}

#[test]
fn a_sentinel_names_a_working_cluster_once_it_knows_the_replica_and_both_other_sentinels_and_the_primary_is_up()
 {
    assert!(names_a_working_cluster(&master("1", "2", "master")));
}

#[test]
fn a_sentinel_that_misses_the_replica_or_a_sentinel_or_sees_the_primary_down_names_no_working_cluster()
 {
    for printed in [
        master("0", "2", "master"),
        master("1", "1", "master"),
        master("1", "0", "master"),
        master("1", "2", "s_down,master"),
        master("1", "2", "o_down,master"),
        "name\nostrel\n".to_owned(),
        String::new(),
    ] {
        assert!(!names_a_working_cluster(&printed), "{printed:?}");
    }
}

#[test]
fn the_config_of_a_sentinel_monitors_the_primary_with_a_quorum_of_two_and_the_short_timeouts() {
    assert_eq!(
        config(address(2, 6379)),
        format!(
            "port 26379\n\
             sentinel monitor {MASTER_NAME} 172.17.0.2 6379 2\n\
             sentinel down-after-milliseconds {MASTER_NAME} 1000\n\
             sentinel failover-timeout {MASTER_NAME} 3000\n\
             sentinel parallel-syncs {MASTER_NAME} 1\n"
        )
    );
}

#[test]
fn a_failover_began_when_the_sentinel_printed_ok_and_not_when_it_printed_an_error() {
    assert!(failover_began("OK\n"));
    for printed in [
        "",
        "NOGOODSLAVE No suitable replica to promote\n",
        "INPROG Failover already in progress\n",
    ] {
        assert!(!failover_began(printed), "{printed:?}");
    }
}
