use std::time::Duration;

use ostrel_config::{ByteSize, ClusterConfig, ConfigDuration, HttpListenerConfig};

use super::*;

fn config_with_request_cap(cap: ByteSize) -> ClusterConfig {
    let mut config = ClusterConfig::from_yaml(
        "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: dev\n    kind: grpc\n    bind: 127.0.0.1:0\n",
    ).expect("the fixture parses");
    config.caps.max_request_bytes = cap;
    config
}

#[test]
fn a_listener_that_sets_no_body_limit_takes_the_request_cap() {
    let config = config_with_request_cap(ByteSize::from_kib(7));

    assert_eq!(
        body_limit(&HttpListenerConfig::default(), &config),
        7 * 1024
    );
}

#[test]
fn a_listener_that_sets_a_body_limit_is_held_to_it_and_not_to_the_cap() {
    let config = config_with_request_cap(ByteSize::from_kib(7));
    let http = HttpListenerConfig {
        max_body_bytes: Some(ByteSize::from_kib(3)),
        ..HttpListenerConfig::default()
    };

    assert_eq!(body_limit(&http, &config), 3 * 1024);
}

#[test]
fn the_waits_of_the_http_calls_are_the_ones_the_listener_and_the_housekeeping_name_each_alone() {
    let mut config = config_with_request_cap(ByteSize::from_kib(7));
    config.housekeeping.poll_interval = ConfigDuration::from_secs(4);
    let http = HttpListenerConfig {
        max_sync_wait: ConfigDuration::from_secs(6),
        sse_keepalive_interval: ConfigDuration::from_secs(9),
        ..HttpListenerConfig::default()
    };

    let settings = calls_settings(&http, &config);

    assert_eq!(settings.max_sync_wait, Duration::from_secs(6));
    assert_eq!(settings.poll_interval, Duration::from_secs(4));
    assert_eq!(settings.sse_keepalive_interval, Duration::from_secs(9));
}

#[test]
fn a_listener_that_sets_neither_takes_the_defaults_of_the_cap_and_of_the_body_read_timeout() {
    let http = HttpListenerConfig::default();

    assert_eq!(event_streams_per_user(&http), 16);
    assert_eq!(body_read_timeout(&http), Duration::from_secs(60));
}

#[test]
fn a_listener_that_sets_the_cap_and_the_body_read_timeout_is_held_to_them() {
    let http = HttpListenerConfig {
        max_event_streams_per_user: 3,
        body_read_timeout: ConfigDuration::from_secs(20),
        ..HttpListenerConfig::default()
    };

    assert_eq!(event_streams_per_user(&http), 3);
    assert_eq!(body_read_timeout(&http), Duration::from_secs(20));
}

#[test]
fn a_token_request_body_has_the_body_read_timeout_of_the_listener_that_sets_it() {
    let http = HttpListenerConfig {
        body_read_timeout: ConfigDuration::from_secs(20),
        ..HttpListenerConfig::default()
    };

    assert_eq!(
        token_body_read_timeout(Some(&http)),
        Duration::from_secs(20)
    );
}

#[test]
fn a_token_request_body_has_the_default_where_no_listener_sets_one() {
    assert_eq!(token_body_read_timeout(None), Duration::from_secs(60));
    assert_eq!(
        token_body_read_timeout(Some(&HttpListenerConfig::default())),
        Duration::from_secs(60)
    );
}
