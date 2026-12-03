use std::path::PathBuf;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{ByteSize, ConfigDuration};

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
    assert_eq!(
        listener.keepalive,
        KeepaliveConfig {
            interval: ConfigDuration::from_secs(20),
            timeout: ConfigDuration::from_secs(10)
        }
    );
    assert_eq!(listener.http, None);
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
    assert!(
        section_error::<ListenerConfig>("kind: grpc\nbind: h:1\n")
            .message()
            .contains("missing field `name`")
    );
    assert!(
        section_error::<ListenerConfig>("name: a\nbind: h:1\n")
            .message()
            .contains("missing field `kind`")
    );
    assert!(
        section_error::<ListenerConfig>("name: a\nkind: grpc\n")
            .message()
            .contains("missing field `bind`")
    );
}

#[test]
fn unknown_listener_kind_is_rejected() {
    let error = section_error::<ListenerConfig>("name: a\nkind: websocket\nbind: h:1\n");
    assert!(error.message().contains("websocket"), "{error}");
}

#[test]
fn listener_bind_without_port_is_rejected() {
    let error = section_error::<ListenerConfig>("name: a\nkind: grpc\nbind: localhost\n");
    assert!(error.message().contains("has no port"), "{error}");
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
    assert!(
        error.message().contains("missing field `key_file`"),
        "{error}"
    );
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
            trusted_proxies: Vec::new(),
            cors: None,
        }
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
    assert!(
        error.message().contains("unknown size unit `MB`"),
        "{error}"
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
    assert!(
        error.message().contains("missing field `allowed_origins`"),
        "{error}"
    );
}

#[test]
fn listener_kinds_are_named_as_in_config() {
    crate::test_support::assert_named(ListenerKind::ALL, ListenerKind::name, &["grpc", "http"]);
}
