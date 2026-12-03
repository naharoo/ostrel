use crate::ConfigDuration;

use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{
    ByteSize, ClusterConfig, Condition, CorsConfig, HostPort, HttpListenerConfig, ListenerConfig,
    ListenerKind, ViolationKind,
};

fn listener(name: &str, kind: &str, bind: &str) -> ListenerConfig {
    parse_section(&format!(
        "{{ name: {name}, kind: {kind}, bind: \"{bind}\" }}"
    ))
}

fn config_with_listeners(listeners: Vec<ListenerConfig>) -> ClusterConfig {
    let mut config = valid_config();
    config.listeners = listeners;
    config
}

fn bind(value: &str) -> HostPort {
    value.parse().expect("valid host:port")
}

fn http_listener(http: HttpListenerConfig) -> ClusterConfig {
    let mut public = listener("public", "http", "0.0.0.0:7710");
    public.http = Some(http);
    config_with_listeners(vec![public])
}

#[test]
fn rejects_config_without_listeners() {
    assert_eq!(
        violations(&config_with_listeners(Vec::new())),
        violation("listeners", ViolationKind::Empty)
    );
}

#[test]
fn rejects_empty_listener_name() {
    assert_eq!(
        violations(&config_with_listeners(vec![listener(
            "\"\"",
            "grpc",
            "0.0.0.0:7700"
        )])),
        violation("listeners[0].name", ViolationKind::Empty)
    );
}

#[test]
fn rejects_duplicate_listener_names() {
    let config = config_with_listeners(vec![
        listener("edge", "grpc", "0.0.0.0:7700"),
        listener("other", "http", "0.0.0.0:7710"),
        listener("edge", "http", "0.0.0.0:7720"),
    ]);
    assert_eq!(
        violations(&config),
        violation(
            "listeners[2].name",
            ViolationKind::Duplicate {
                first_key: "listeners[0].name".to_owned()
            }
        )
    );
}

#[test]
fn rejects_identical_listener_binds() {
    let config = config_with_listeners(vec![
        listener("internal", "grpc", "0.0.0.0:7700"),
        listener("public", "http", "0.0.0.0:7700"),
    ]);
    assert_eq!(
        violations(&config),
        violation(
            "listeners[1].bind",
            ViolationKind::BindConflict {
                other_key: "listeners[0].bind".to_owned()
            }
        )
    );
}

#[test]
fn wildcard_host_conflicts_with_any_host_on_the_same_port() {
    for (first, second) in [
        ("0.0.0.0:7700", "127.0.0.1:7700"),
        ("10.0.0.5:7700", "0.0.0.0:7700"),
        ("[::]:7700", "[::1]:7700"),
        ("0.0.0.0:7700", "[::]:7700"),
    ] {
        let config = config_with_listeners(vec![
            listener("internal", "grpc", first),
            listener("public", "http", second),
        ]);
        assert_eq!(
            violations(&config),
            violation(
                "listeners[1].bind",
                ViolationKind::BindConflict {
                    other_key: "listeners[0].bind".to_owned()
                }
            ),
            "{first} vs {second}"
        );
    }
}

#[test]
fn host_names_compare_case_insensitively() {
    let config = config_with_listeners(vec![
        listener("internal", "grpc", "LocalHost:7700"),
        listener("public", "http", "localhost:7700"),
    ]);
    assert_eq!(
        violations(&config),
        violation(
            "listeners[1].bind",
            ViolationKind::BindConflict {
                other_key: "listeners[0].bind".to_owned()
            }
        )
    );
}

#[test]
fn distinct_ports_or_distinct_specific_hosts_do_not_conflict() {
    let config = config_with_listeners(vec![
        listener("a", "grpc", "0.0.0.0:7700"),
        listener("b", "http", "0.0.0.0:7710"),
        listener("c", "grpc", "10.0.0.1:7720"),
        listener("d", "http", "10.0.0.2:7720"),
    ]);
    assert_eq!(violations(&config), []);
}

#[test]
fn port_zero_never_conflicts() {
    let config = config_with_listeners(vec![
        listener("internal", "grpc", "0.0.0.0:0"),
        listener("public", "http", "0.0.0.0:0"),
    ]);
    assert_eq!(violations(&config), []);
}

#[test]
fn control_bind_must_not_conflict_with_a_listener() {
    let mut config = valid_config();
    config.control.bind = bind("0.0.0.0:7700");
    assert_eq!(
        violations(&config),
        violation(
            "control.bind",
            ViolationKind::BindConflict {
                other_key: "listeners[0].bind".to_owned()
            }
        )
    );
}

#[test]
fn ops_bind_must_not_conflict_with_control_bind() {
    let mut config = valid_config();
    config.ops.bind = bind("127.0.0.1:7790");
    assert_eq!(
        violations(&config),
        violation(
            "ops.bind",
            ViolationKind::BindConflict {
                other_key: "control.bind".to_owned()
            }
        )
    );
}

#[test]
fn rejects_listener_exposing_no_labels() {
    let mut config = valid_config();
    config.listeners[0].expose.clear();
    assert_eq!(
        violations(&config),
        violation("listeners[0].expose", ViolationKind::Empty)
    );
}

#[test]
fn rejects_empty_expose_label() {
    let mut config = valid_config();
    config.listeners[0].expose = vec!["internal".to_owned(), String::new()];
    assert_eq!(
        violations(&config),
        violation("listeners[0].expose[1]", ViolationKind::Empty)
    );
}

#[test]
fn rejects_http_settings_on_grpc_listener() {
    let mut config = valid_config();
    config.listeners[0].http = Some(HttpListenerConfig::default());
    assert_eq!(
        violations(&config),
        violation(
            "listeners[0].http",
            ViolationKind::NotAllowed {
                when: Condition::ListenerKindIs(ListenerKind::Grpc)
            }
        )
    );
}

#[test]
fn accepts_http_settings_on_http_listener() {
    assert_eq!(
        violations(&http_listener(HttpListenerConfig::default())),
        []
    );
}

#[test]
fn rejects_zero_keepalive_interval_and_timeout() {
    let mut config = valid_config();
    config.listeners[0].keepalive.interval = ConfigDuration::ZERO;
    config.listeners[0].keepalive.timeout = ConfigDuration::ZERO;
    assert_eq!(
        violations(&config),
        [
            (
                "listeners[0].keepalive.interval",
                ViolationKind::NotPositive
            ),
            ("listeners[0].keepalive.timeout", ViolationKind::NotPositive),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_zero_connection_limits() {
    let mut config = valid_config();
    config.listeners[0].max_connections = 0;
    config.listeners[0].max_concurrent_streams_per_connection = 0;
    assert_eq!(
        violations(&config),
        [
            ("listeners[0].max_connections", ViolationKind::NotPositive),
            (
                "listeners[0].max_concurrent_streams_per_connection",
                ViolationKind::NotPositive
            ),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_zero_sse_keepalive_interval() {
    let http = HttpListenerConfig {
        sse_keepalive_interval: ConfigDuration::ZERO,
        ..HttpListenerConfig::default()
    };
    assert_eq!(
        violations(&http_listener(http)),
        violation(
            "listeners[0].http.sse_keepalive_interval",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn rejects_zero_max_body_bytes() {
    let http = HttpListenerConfig {
        max_body_bytes: Some(ByteSize::from_bytes(0)),
        ..HttpListenerConfig::default()
    };
    assert_eq!(
        violations(&http_listener(http)),
        violation(
            "listeners[0].http.max_body_bytes",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn accepts_valid_trusted_proxy_cidrs() {
    let http = HttpListenerConfig {
        trusted_proxies: [
            "10.0.0.0/8",
            "192.168.1.7/32",
            "0.0.0.0/0",
            "fd00::/8",
            "::1/128",
        ]
        .map(str::to_owned)
        .to_vec(),
        ..HttpListenerConfig::default()
    };
    assert_eq!(violations(&http_listener(http)), []);
}

#[test]
fn rejects_malformed_trusted_proxy_cidrs() {
    for cidr in [
        "10.0.0.0",
        "10.0.0.0/33",
        "fd00::/129",
        "proxy.internal/8",
        "10.0.0.0/-1",
        "10.0.0.0/",
        "/8",
        "10.0.0.0/8 ",
        "",
    ] {
        let http = HttpListenerConfig {
            trusted_proxies: vec![cidr.to_owned()],
            ..HttpListenerConfig::default()
        };
        assert_eq!(
            violations(&http_listener(http)),
            violation(
                "listeners[0].http.trusted_proxies[0]",
                ViolationKind::InvalidCidr
            ),
            "{cidr:?}"
        );
    }
}

#[test]
fn rejects_cors_without_allowed_origins() {
    let http = HttpListenerConfig {
        cors: Some(CorsConfig {
            allowed_origins: Vec::new(),
            max_age: None,
        }),
        ..HttpListenerConfig::default()
    };
    assert_eq!(
        violations(&http_listener(http)),
        violation(
            "listeners[0].http.cors.allowed_origins",
            ViolationKind::Empty
        )
    );
}

#[test]
fn default_expose_labels_served_by_some_listener_pass() {
    let mut public = listener("public", "http", "0.0.0.0:7710");
    public.expose = vec!["public".to_owned()];
    let mut config = valid_config();
    config.listeners.push(public);
    config.defaults.op_policy.expose = vec!["public".to_owned(), "internal".to_owned()];
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_default_expose_label_served_by_no_listener() {
    let mut config = valid_config();
    config.defaults.op_policy.expose = vec!["internal".to_owned(), "partner".to_owned()];
    assert_eq!(
        violations(&config),
        violation(
            "defaults.op_policy.expose[1]",
            ViolationKind::UnservedLabel {
                label: "partner".to_owned()
            }
        )
    );
}

#[test]
fn rejects_empty_default_expose_label() {
    let mut config = valid_config();
    config.defaults.op_policy.expose = vec![String::new()];
    assert_eq!(
        violations(&config),
        violation("defaults.op_policy.expose[0]", ViolationKind::Empty)
    );
}
