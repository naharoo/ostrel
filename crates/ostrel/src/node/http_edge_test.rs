use ostrel_config::{ByteSize, ClusterConfig, HttpListenerConfig};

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
