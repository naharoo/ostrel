use std::path::PathBuf;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{ByteSize, Cidr, ConfigDuration};

#[test]
fn default_expose_label_is_internal() {
    assert_eq!(DEFAULT_EXPOSE_LABEL, "internal");
}

#[test]
fn listener_defaults_match_the_spec() {
    let listener: ListenerConfig =
        parse_section("name: internal\nkind: grpc\nbind: 0.0.0.0:7700\n");
    assert_eq!(listener.tls, None);
    assert_eq!(listener.expose, [DEFAULT_EXPOSE_LABEL]);
    assert!(listener.require_client_auth);
    assert!(listener.accept_user_auth);
    assert_eq!(listener.serve_oauth, None);
    assert_eq!(listener.max_connections, 10_000);
    assert_eq!(listener.max_concurrent_streams_per_connection, 1000);
    assert_eq!(listener.max_streams_per_user, 64);
    assert_eq!(
        listener.keepalive,
        KeepaliveConfig {
            interval: ConfigDuration::from_secs(20),
            timeout: ConfigDuration::from_secs(10)
        }
    );
    assert_eq!(listener.http, None);
    assert_eq!(listener.trusted_proxies, []);
    assert_eq!(listener.max_message_bytes, ByteSize::from_mib(32));
}

#[test]
fn a_listener_may_set_its_largest_message() {
    let listener: ListenerConfig =
        parse_section("name: a\nkind: grpc\nbind: h:1\nmax_message_bytes: 8MiB\n");

    assert_eq!(listener.max_message_bytes, ByteSize::from_mib(8));
}

#[test]
fn a_listener_may_set_the_streams_a_user_may_hold() {
    let listener: ListenerConfig =
        parse_section("name: a\nkind: grpc\nbind: h:1\nmax_streams_per_user: 5\n");

    assert_eq!(listener.max_streams_per_user, 5);
}

#[test]
fn the_streams_a_user_may_hold_survive_a_round_trip_through_the_canonical_form() {
    let listener: ListenerConfig =
        parse_section("name: a\nkind: grpc\nbind: h:1\nmax_streams_per_user: 5\n");

    let written = serde_json::to_value(&listener).unwrap();
    let again: ListenerConfig = serde_json::from_value(written.clone()).unwrap();

    assert_eq!(again, listener, "{written}");
    assert_eq!(written["max_streams_per_user"], 5, "{written}");
}

#[test]
fn trusted_proxies_are_parsed_on_grpc_and_http_listeners() {
    for kind in ["grpc", "http"] {
        let listener: ListenerConfig = parse_section(&format!(
            "name: a\nkind: {kind}\nbind: h:1\ntrusted_proxies: [127.0.0.1/32, fd00::/8]\n"
        ));
        assert_eq!(
            listener.trusted_proxies,
            [
                "127.0.0.1/32".parse::<Cidr>().unwrap(),
                "fd00::/8".parse::<Cidr>().unwrap()
            ],
            "{kind}"
        );
    }
}

#[test]
fn a_malformed_trusted_proxy_fails_the_parse() {
    let error = section_error::<ListenerConfig>(
        "name: a\nkind: grpc\nbind: h:1\ntrusted_proxies: [10.0.0.0/33]\n",
    );
    assert_eq!(
        error.message(),
        "`10.0.0.0/33` has a prefix length above 32"
    );
}

#[test]
fn trusted_proxies_are_no_longer_an_http_setting() {
    let error = section_error::<HttpListenerConfig>("trusted_proxies: [10.0.0.0/8]\n");
    assert_eq!(
        error.message(),
        "unknown field `trusted_proxies`, expected one of sse_keepalive_interval, max_sync_wait, max_body_bytes, max_event_streams_per_user, body_read_timeout, cors"
    );
}

#[test]
fn grpc_listener_serves_oauth_by_default() {
    let listener: ListenerConfig = parse_section("name: a\nkind: grpc\nbind: h:1\n");
    assert!(listener.serves_oauth());
}

#[test]
fn http_listener_does_not_serve_oauth_by_default() {
    let listener: ListenerConfig = parse_section("name: a\nkind: http\nbind: h:1\n");
    assert!(!listener.serves_oauth());
}

#[test]
fn explicit_serve_oauth_overrides_the_kind_default() {
    let grpc: ListenerConfig =
        parse_section("name: a\nkind: grpc\nbind: h:1\nserve_oauth: false\n");
    let http: ListenerConfig = parse_section("name: a\nkind: http\nbind: h:1\nserve_oauth: true\n");
    assert!(!grpc.serves_oauth());
    assert!(http.serves_oauth());
}

#[test]
fn listener_requires_name_kind_and_bind() {
    assert_eq!(
        section_error::<ListenerConfig>("kind: grpc\nbind: h:1\n").message(),
        "missing field `name`"
    );
    assert_eq!(
        section_error::<ListenerConfig>("name: a\nbind: h:1\n").message(),
        "missing field `kind`"
    );
    assert_eq!(
        section_error::<ListenerConfig>("name: a\nkind: grpc\n").message(),
        "missing field `bind`"
    );
}

#[test]
fn unknown_listener_kind_is_rejected() {
    let error = section_error::<ListenerConfig>("name: a\nkind: websocket\nbind: h:1\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"websocket\", expected one of `grpc`, `http`"
    );
}

#[test]
fn listener_bind_without_port_is_rejected() {
    let error = section_error::<ListenerConfig>("name: a\nkind: grpc\nbind: localhost\n");
    assert_eq!(
        error.message(),
        "`localhost` has no port; expected host:port"
    );
}

#[test]
fn listener_tls_requires_cert_and_key() {
    let listener: ListenerConfig = parse_section(
        "name: a\nkind: grpc\nbind: h:1\ntls: { cert_file: /c.pem, key_file: /k.pem }\n",
    );
    assert_eq!(
        listener.tls,
        Some(ListenerTls {
            cert_file: PathBuf::from("/c.pem"),
            key_file: PathBuf::from("/k.pem")
        })
    );
    let error = section_error::<ListenerConfig>(
        "name: a\nkind: grpc\nbind: h:1\ntls: { cert_file: /c.pem }\n",
    );
    assert_eq!(error.message(), "missing field `key_file`");
}

#[test]
fn http_listener_defaults_match_the_spec() {
    let http: HttpListenerConfig = parse_section("{}");
    assert_eq!(
        http,
        HttpListenerConfig {
            sse_keepalive_interval: ConfigDuration::from_secs(15),
            max_sync_wait: ConfigDuration::from_mins(1),
            max_body_bytes: None,
            max_event_streams_per_user: 16,
            body_read_timeout: ConfigDuration::from_mins(1),
            cors: None,
        }
    );
}

#[test]
fn http_event_stream_cap_and_body_read_timeout_are_read_when_set() {
    let http: HttpListenerConfig =
        parse_section("max_event_streams_per_user: 3\nbody_read_timeout: 20s\n");
    assert_eq!(http.max_event_streams_per_user, 3);
    assert_eq!(http.body_read_timeout, ConfigDuration::from_secs(20));
}

#[test]
fn http_event_stream_cap_rejects_a_negative_number_and_a_text() {
    assert_eq!(
        section_error::<HttpListenerConfig>("max_event_streams_per_user: -1\n").message(),
        "invalid u32"
    );
    assert_eq!(
        section_error::<HttpListenerConfig>("max_event_streams_per_user: many\n").message(),
        "invalid u32"
    );
}

#[test]
fn http_max_body_bytes_defaults_to_the_request_cap() {
    let http: HttpListenerConfig = parse_section("{}");
    assert_eq!(
        http.max_body_bytes(ByteSize::from_mib(16)),
        ByteSize::from_mib(16)
    );
    let http: HttpListenerConfig = parse_section("max_body_bytes: 2MiB\n");
    assert_eq!(
        http.max_body_bytes(ByteSize::from_mib(16)),
        ByteSize::from_mib(2)
    );
}

#[test]
fn http_max_body_bytes_rejects_si_unit() {
    let error = section_error::<HttpListenerConfig>("max_body_bytes: 2MB\n");
    assert_eq!(
        error.message(),
        "unknown size unit `MB` in `2MB`; use KiB, MiB, GiB or TiB"
    );
}

#[test]
fn cors_is_read_when_present() {
    let http: HttpListenerConfig =
        parse_section("cors: { allowed_origins: [\"https://a.example\"], max_age: 10m }\n");
    assert_eq!(
        http.cors,
        Some(CorsConfig {
            allowed_origins: vec!["https://a.example".to_owned()],
            max_age: Some(ConfigDuration::from_mins(10))
        })
    );
}

#[test]
fn cors_requires_allowed_origins() {
    let error = section_error::<HttpListenerConfig>("cors: { max_age: 10m }\n");
    assert_eq!(error.message(), "missing field `allowed_origins`");
}

#[test]
fn listener_kinds_are_named_as_in_config() {
    crate::test_support::assert_named(ListenerKind::ALL, ListenerKind::name, &["grpc", "http"]);
}
