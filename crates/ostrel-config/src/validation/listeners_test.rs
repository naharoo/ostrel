use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{
    ByteSize, ClusterConfig, Condition, ConfigDuration, CorsConfig, HostPort, HttpListenerConfig,
    ListenerConfig, ListenerKind, MetadataConfig, UserTokens, ViolationKind, least_message_bytes,
};

/// The floor above the larger cap, spelled out so that changing the allowance fails a test: 17 bytes of gRPC
/// framing and nested fields, 286 of a sealed payload's envelope (3 of header, a 255-byte DEK id, a 12-byte nonce
/// and a 16-byte tag), 2048 of the names an op's frame carries, the bounds of the fields a frame carries beside its
/// payload, the fixed fields of an invocation, and the 8 KiB of custom metadata the default allows with what each of its 32 entries adds to a message.
const LARGEST_CAP_FLOOR_OVERHEAD: u64 = 17
    + 286
    + 2048
    + ostrel_gateway_proto::frame_bounds::BOUNDED_FIELDS_BYTES
    + ostrel_gateway_proto::frame_bounds::INVOCATION_FIXED_FIELDS_BYTES
    + 8 * 1024
    + 32 * METADATA_ENTRY_FRAMING_BYTES;

/// What one custom metadata entry adds to a message beside its key and its value: the tag and the length of the
/// entry, and the tag and the length of its key and of its value, each length of at most 2 bytes.
const METADATA_ENTRY_FRAMING_BYTES: u64 = 3 + 2 * 3;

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
fn rejects_a_listener_that_lets_a_user_hold_no_stream() {
    let mut config = valid_config();
    config.listeners[0].max_streams_per_user = 0;
    assert_eq!(
        violations(&config),
        [(
            "listeners[0].max_streams_per_user",
            ViolationKind::NotPositive
        )]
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
fn rejects_a_cap_of_zero_event_streams_per_user() {
    let http = HttpListenerConfig {
        max_event_streams_per_user: 0,
        ..HttpListenerConfig::default()
    };
    assert_eq!(
        violations(&http_listener(http)),
        violation(
            "listeners[0].http.max_event_streams_per_user",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn accepts_a_cap_of_one_event_stream_per_user() {
    let http = HttpListenerConfig {
        max_event_streams_per_user: 1,
        ..HttpListenerConfig::default()
    };
    assert_eq!(violations(&http_listener(http)), Vec::new());
}

#[test]
fn rejects_a_zero_body_read_timeout() {
    let http = HttpListenerConfig {
        body_read_timeout: ConfigDuration::ZERO,
        ..HttpListenerConfig::default()
    };
    assert_eq!(
        violations(&http_listener(http)),
        violation(
            "listeners[0].http.body_read_timeout",
            ViolationKind::NotPositive
        )
    );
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

fn without_client_auth(listeners: Vec<ListenerConfig>) -> ClusterConfig {
    let mut config = with_a_user_issuer(config_with_listeners(listeners));
    config.auth.client = None;
    config
}

fn needs_client_auth_section(key: &str) -> (String, ViolationKind) {
    (
        key.to_owned(),
        ViolationKind::NeedsSection {
            section: "auth.client",
        },
    )
}

#[test]
fn rejects_a_grpc_listener_that_requires_client_auth_without_the_auth_client_section() {
    let config = without_client_auth(vec![listener("internal", "grpc", "0.0.0.0:7700")]);
    assert_eq!(
        violations(&config),
        [needs_client_auth_section(
            "listeners[0].require_client_auth"
        )]
    );
}

#[test]
fn rejects_an_http_listener_that_requires_client_auth_without_the_auth_client_section() {
    let config = without_client_auth(vec![listener("public", "http", "0.0.0.0:7710")]);
    assert_eq!(
        violations(&config),
        [needs_client_auth_section(
            "listeners[0].require_client_auth"
        )]
    );
}

#[test]
fn rejects_a_listener_that_says_it_requires_client_auth_without_the_section() {
    let mut internal = listener("internal", "grpc", "0.0.0.0:7700");
    internal.require_client_auth = true;
    assert_eq!(
        violations(&without_client_auth(vec![internal])),
        [needs_client_auth_section(
            "listeners[0].require_client_auth"
        )]
    );
}

#[test]
fn accepts_listeners_that_do_not_require_client_auth_without_the_section() {
    for kind in ["grpc", "http"] {
        let mut open = listener("open", kind, "0.0.0.0:7700");
        open.require_client_auth = false;
        assert_eq!(violations(&without_client_auth(vec![open])), [], "{kind}");
    }
}

#[test]
fn accepts_listeners_that_require_client_auth_when_the_section_is_there() {
    let config = config_with_listeners(vec![
        listener("internal", "grpc", "0.0.0.0:7700"),
        listener("public", "http", "0.0.0.0:7710"),
    ]);
    assert!(config.auth.client.is_some());
    assert_eq!(violations(&config), []);
}

#[test]
fn reports_every_listener_that_requires_client_auth_in_listener_order() {
    let mut open = listener("open", "grpc", "0.0.0.0:7710");
    open.require_client_auth = false;
    let config = without_client_auth(vec![
        listener("first", "grpc", "0.0.0.0:7700"),
        open,
        listener("third", "http", "0.0.0.0:7720"),
    ]);
    assert_eq!(
        violations(&config),
        [
            needs_client_auth_section("listeners[0].require_client_auth"),
            needs_client_auth_section("listeners[2].require_client_auth"),
        ]
    );
}

#[test]
fn reports_the_missing_section_beside_the_other_violations_of_the_listeners() {
    let config = without_client_auth(vec![
        listener("internal", "grpc", "0.0.0.0:7700"),
        listener("internal", "http", "0.0.0.0:7710"),
    ]);
    assert_eq!(
        violations(&config),
        [
            (
                "listeners[1].name".to_owned(),
                ViolationKind::Duplicate {
                    first_key: "listeners[0].name".to_owned()
                }
            ),
            needs_client_auth_section("listeners[0].require_client_auth"),
            needs_client_auth_section("listeners[1].require_client_auth"),
        ]
    );
}

#[test]
fn the_missing_section_is_described_with_its_key_and_the_listener_that_needs_it() {
    let config = without_client_auth(vec![listener("internal", "grpc", "0.0.0.0:7700")]);
    assert_eq!(
        config
            .validate()
            .expect_err("the section is missing")
            .to_string(),
        "1 structural violations in the cluster config:\n  `listeners[0].require_client_auth`: needs the `auth.client` section, which the config does not have"
    );
}

fn listener_taking(name: &str, bind: &str, client: bool, user: bool) -> ListenerConfig {
    let mut taking = listener(name, "grpc", bind);
    taking.require_client_auth = client;
    taking.accept_user_auth = user;
    taking
}

fn nothing_could_authenticate(key: &str) -> (String, ViolationKind) {
    (key.to_owned(), ViolationKind::NothingCouldAuthenticate)
}

#[test]
fn rejects_a_listener_that_takes_no_client_auth_and_no_user_auth_at_its_accept_user_auth_key() {
    let config = config_with_listeners(vec![listener_taking(
        "public",
        "0.0.0.0:7700",
        false,
        false,
    )]);

    assert_eq!(
        violations(&config),
        [nothing_could_authenticate("listeners[0].accept_user_auth")]
    );
}

fn with_a_user_issuer(mut config: ClusterConfig) -> ClusterConfig {
    config.auth.user = Some(parse_section(
        "{ issuers: [{ name: corp, issuer: \"https://idp.acme.com\", audiences: [ostrel-api] }] }",
    ));
    config
}

fn needs_user_auth_section(key: &str) -> (String, ViolationKind) {
    (
        key.to_owned(),
        ViolationKind::NeedsSection {
            section: "auth.user",
        },
    )
}

#[test]
fn rejects_a_listener_that_takes_user_auth_alone_where_the_config_trusts_no_user_issuer() {
    let public = vec![listener_taking("public", "0.0.0.0:7700", false, true)];
    let mut no_issuer = config_with_listeners(public.clone());
    no_issuer.auth.user = Some(parse_section("{ issuers: [] }"));

    for config in [config_with_listeners(public), no_issuer] {
        assert_eq!(
            violations(&config),
            [needs_user_auth_section("listeners[0].accept_user_auth")]
        );
    }
}

#[test]
fn does_not_ask_for_a_user_issuer_of_a_node_that_reads_user_tokens_unverified() {
    let config =
        config_with_listeners(vec![listener_taking("public", "0.0.0.0:7700", false, true)]);

    assert_eq!(
        config.validate_for(UserTokens::ReadUnverified),
        Ok(()),
        "no issuer is trusted and none is needed where no token is verified"
    );
    assert_eq!(
        violations(&config),
        [needs_user_auth_section("listeners[0].accept_user_auth")],
        "a node that verifies them still asks"
    );
}

#[test]
fn a_node_that_reads_user_tokens_unverified_still_refuses_a_listener_nobody_could_authenticate_on()
{
    let config = config_with_listeners(vec![listener_taking("dead", "0.0.0.0:7700", false, false)]);

    assert_eq!(
        config
            .validate_for(UserTokens::ReadUnverified)
            .unwrap_err()
            .violations()
            .iter()
            .map(|violation| (violation.key().to_owned(), violation.kind().clone()))
            .collect::<Vec<_>>(),
        [nothing_could_authenticate("listeners[0].accept_user_auth")]
    );
}

#[test]
fn accepts_a_listener_that_takes_user_auth_alone_where_the_config_names_a_user_issuer() {
    let config = with_a_user_issuer(config_with_listeners(vec![listener_taking(
        "public",
        "0.0.0.0:7700",
        false,
        true,
    )]));

    assert!(config.validate().is_ok());
}

#[test]
fn does_not_ask_for_a_user_issuer_of_a_listener_that_requires_client_auth() {
    for user in [true, false] {
        let config =
            config_with_listeners(vec![listener_taking("edge", "0.0.0.0:7700", true, user)]);

        assert!(config.validate().is_ok(), "accept_user_auth {user}");
    }
}

#[test]
fn reports_the_missing_user_issuer_once_for_each_listener_that_needs_it_and_not_where_nothing_could_authenticate()
 {
    let config = config_with_listeners(vec![
        listener_taking("a", "0.0.0.0:7700", false, true),
        listener_taking("fine", "0.0.0.0:7710", true, true),
        listener_taking("dead", "0.0.0.0:7720", false, false),
        listener_taking("b", "0.0.0.0:7730", false, true),
    ]);

    assert_eq!(
        violations(&config),
        [
            needs_user_auth_section("listeners[0].accept_user_auth"),
            nothing_could_authenticate("listeners[2].accept_user_auth"),
            needs_user_auth_section("listeners[3].accept_user_auth"),
        ]
    );
}

#[test]
fn accepts_every_other_shape_of_the_two_auth_flags() {
    for (client, user) in [(true, true), (true, false), (false, true)] {
        let config = with_a_user_issuer(config_with_listeners(vec![listener_taking(
            "edge",
            "0.0.0.0:7700",
            client,
            user,
        )]));

        assert!(
            config.validate().is_ok(),
            "require_client_auth {client}, accept_user_auth {user}"
        );
    }
}

#[test]
fn reports_each_listener_that_takes_no_auth_at_its_own_index_in_listener_order() {
    let config = with_a_user_issuer(config_with_listeners(vec![
        listener_taking("dead-a", "0.0.0.0:7700", false, false),
        listener_taking("fine", "0.0.0.0:7710", false, true),
        listener_taking("dead-b", "0.0.0.0:7720", false, false),
    ]));

    assert_eq!(
        violations(&config),
        [
            nothing_could_authenticate("listeners[0].accept_user_auth"),
            nothing_could_authenticate("listeners[2].accept_user_auth"),
        ]
    );
}

#[test]
fn describes_the_violation_with_both_ways_to_fix_it() {
    let message = ViolationKind::NothingCouldAuthenticate.to_string();

    assert_eq!(
        message,
        "no caller could authenticate: set `accept_user_auth` or `require_client_auth` on the listener"
    );
}

fn config_with_message_limit(
    message: ByteSize,
    request: ByteSize,
    response: ByteSize,
) -> ClusterConfig {
    let mut grpc = listener("internal", "grpc", "0.0.0.0:7700");
    grpc.max_message_bytes = message;
    let mut config = config_with_listeners(vec![grpc]);
    config.caps.max_request_bytes = request;
    config.caps.max_response_bytes = response;
    config
}

#[test]
fn rejects_a_zero_largest_message() {
    let config = config_with_message_limit(
        ByteSize::from_bytes(0),
        ByteSize::from_mib(1),
        ByteSize::from_mib(1),
    );

    assert_eq!(
        violations(&config),
        violation("listeners[0].max_message_bytes", ViolationKind::NotPositive)
    );
}

#[test]
fn rejects_a_largest_message_below_the_request_cap() {
    let config = config_with_message_limit(
        ByteSize::from_mib(2),
        ByteSize::from_mib(3),
        ByteSize::from_mib(1),
    );

    assert_eq!(
        violations(&config),
        violation(
            "listeners[0].max_message_bytes",
            ViolationKind::TooSmallForCaps {
                least: 3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD
            }
        )
    );
}

#[test]
fn rejects_a_largest_message_below_the_response_cap() {
    let config = config_with_message_limit(
        ByteSize::from_mib(2),
        ByteSize::from_mib(1),
        ByteSize::from_mib(3),
    );

    assert_eq!(
        violations(&config),
        violation(
            "listeners[0].max_message_bytes",
            ViolationKind::TooSmallForCaps {
                least: 3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD
            }
        )
    );
}

#[test]
fn rejects_a_largest_message_exactly_the_larger_cap() {
    let config = config_with_message_limit(
        ByteSize::from_mib(3),
        ByteSize::from_mib(1),
        ByteSize::from_mib(3),
    );

    assert_eq!(
        violations(&config),
        violation(
            "listeners[0].max_message_bytes",
            ViolationKind::TooSmallForCaps {
                least: 3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD
            }
        )
    );
}

#[test]
fn rejects_a_largest_message_one_byte_short_of_the_larger_cap_and_its_framing() {
    let config = config_with_message_limit(
        ByteSize::from_bytes(3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD - 1),
        ByteSize::from_mib(3),
        ByteSize::from_mib(1),
    );

    assert_eq!(
        violations(&config),
        violation(
            "listeners[0].max_message_bytes",
            ViolationKind::TooSmallForCaps {
                least: 3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD
            }
        )
    );
}

#[test]
fn accepts_a_largest_message_of_the_larger_cap_and_its_framing() {
    for (request, response) in [
        (ByteSize::from_mib(3), ByteSize::from_mib(1)),
        (ByteSize::from_mib(1), ByteSize::from_mib(3)),
    ] {
        let config = config_with_message_limit(
            ByteSize::from_bytes(3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD),
            request,
            response,
        );

        assert_eq!(violations(&config), Vec::new());
    }
}

#[test]
fn a_largest_message_is_not_checked_on_an_http_listener() {
    let mut http = listener("web", "http", "0.0.0.0:8080");
    http.max_message_bytes = ByteSize::from_bytes(0);
    let mut config = config_with_listeners(vec![http]);
    config.caps.max_request_bytes = ByteSize::from_mib(64);

    assert_eq!(violations(&config), Vec::new());
}

fn metadata_allowing(max_entries: u32, max_total_bytes: u64) -> MetadataConfig {
    MetadataConfig {
        max_entries,
        max_total_bytes: ByteSize::from_bytes(max_total_bytes),
        ..MetadataConfig::default()
    }
}

#[test]
fn the_floor_moves_with_the_total_bytes_of_custom_metadata_by_exactly_that_amount() {
    let cap = 3 * 1024 * 1024;

    let small = least_message_bytes(cap, &metadata_allowing(32, 1024));
    let large = least_message_bytes(cap, &metadata_allowing(32, 1024 + 5000));

    assert_eq!(large - small, 5000);
}

#[test]
fn the_floor_moves_with_the_number_of_custom_metadata_entries_by_what_each_adds_to_a_message() {
    let cap = 3 * 1024 * 1024;

    let few = least_message_bytes(cap, &metadata_allowing(32, 8192));
    let many = least_message_bytes(cap, &metadata_allowing(64, 8192));

    assert_eq!(many - few, 32 * METADATA_ENTRY_FRAMING_BYTES);
}

#[test]
fn a_listener_is_refused_at_the_floor_its_own_metadata_bounds_set() {
    let mut config = config_with_message_limit(
        ByteSize::from_bytes(3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD),
        ByteSize::from_mib(3),
        ByteSize::from_mib(1),
    );
    config.metadata = metadata_allowing(32, 8192 + 100);

    assert_eq!(
        violations(&config),
        violation(
            "listeners[0].max_message_bytes",
            ViolationKind::TooSmallForCaps {
                least: 3 * 1024 * 1024 + LARGEST_CAP_FLOOR_OVERHEAD + 100
            }
        )
    );
}

#[test]
fn a_listener_refused_for_its_message_size_is_told_what_the_least_is_made_of() {
    assert_eq!(
        ViolationKind::TooSmallForCaps { least: 7 }.to_string(),
        "must be at least 7 bytes: the larger of `caps.max_request_bytes` and `caps.max_response_bytes`, the framing of a message, a sealed payload's envelope, the names of an op, the bounded fields of a call, and `metadata.max_total_bytes` with the framing of its `metadata.max_entries` entries"
    );
}
