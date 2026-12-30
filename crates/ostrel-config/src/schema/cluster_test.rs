use std::path::PathBuf;

use super::*;
use crate::test_support::{MINIMAL_CONFIG, parse_with};
use crate::{BackendKind, ConfigDuration, ListenerKind, Location, SecretRef};

#[test]
fn minimal_config_parses_required_sections() {
    let config = ClusterConfig::from_yaml(MINIMAL_CONFIG).unwrap();
    assert_eq!(config.cluster.name, "test");
    assert_eq!(config.backend.kind, BackendKind::Memory);
    assert_eq!(config.listeners.len(), 1);
    assert_eq!(config.listeners[0].name, "internal");
    assert_eq!(config.listeners[0].kind, ListenerKind::Grpc);
    assert_eq!(config.listeners[0].bind.to_string(), "0.0.0.0:7700");
}

#[test]
fn optional_sections_take_their_defaults_when_absent() {
    let config = ClusterConfig::from_yaml(MINIMAL_CONFIG).unwrap();
    assert_eq!(config.node, NodeConfig::default());
    assert_eq!(config.control, ControlConfig::default());
    assert_eq!(config.ops, OpsConfig::default());
    assert_eq!(config.responders, RespondersConfig::default());
    assert_eq!(config.defaults, DefaultsConfig::default());
    assert_eq!(config.caps, CapsConfig::default());
    assert_eq!(config.groups, GroupsConfig::default());
    assert_eq!(config.tenancy, TenancyConfig::default());
    assert_eq!(config.metadata, MetadataConfig::default());
    assert_eq!(config.auth, AuthConfig::default());
    assert_eq!(config.registry, RegistryConfig::default());
    assert_eq!(config.quotas, Vec::new());
    assert_eq!(config.crypto, CryptoConfig::default());
    assert_eq!(config.observability, ObservabilityConfig::default());
    assert_eq!(config.audit, AuditConfig::default());
    assert_eq!(config.housekeeping, HousekeepingConfig::default());
    assert_eq!(config.sdk, SdkConfig::default());
}

#[test]
fn missing_cluster_section_is_rejected() {
    let error = ClusterConfig::from_yaml("backend: { kind: memory }\nlisteners: []\n").unwrap_err();
    assert_eq!(error.message(), "missing field `cluster`");
}

#[test]
fn missing_cluster_name_is_rejected() {
    let error = ClusterConfig::from_yaml("cluster: {}\nbackend: { kind: memory }\nlisteners: []\n")
        .unwrap_err();
    assert_eq!(error.message(), "missing field `name`");
}

#[test]
fn missing_backend_section_is_rejected() {
    let error = ClusterConfig::from_yaml("cluster: { name: t }\nlisteners: []\n").unwrap_err();
    assert_eq!(error.message(), "missing field `backend`");
}

#[test]
fn missing_backend_kind_is_rejected() {
    let error =
        ClusterConfig::from_yaml("cluster: { name: t }\nbackend: {}\nlisteners: []\n").unwrap_err();
    assert_eq!(error.message(), "missing field `kind`");
}

#[test]
fn missing_listeners_section_is_rejected() {
    let error =
        ClusterConfig::from_yaml("cluster: { name: t }\nbackend: { kind: memory }\n").unwrap_err();
    assert_eq!(error.message(), "missing field `listeners`");
}

#[test]
fn empty_document_is_rejected() {
    let error = ClusterConfig::from_yaml("").unwrap_err();
    assert_eq!(error.message(), "unexpected end of input");
    assert_eq!(error.location(), Some(Location { line: 1, column: 1 }));
}

fn assert_unknown_key_rejected(yaml: &str, expected_message: &str) {
    let expected_line = yaml
        .lines()
        .position(|line| line.contains("bogus"))
        .expect("case contains `bogus`")
        + 1;
    let expected_column = yaml
        .lines()
        .nth(expected_line - 1)
        .and_then(|line| line.find("bogus"))
        .unwrap()
        + 1;
    let error = ClusterConfig::from_yaml(yaml).expect_err(yaml);
    assert_eq!(error.message(), expected_message, "case:\n{yaml}");
    assert_eq!(
        error.location(),
        Some(Location {
            line: u64::try_from(expected_line).unwrap(),
            column: u64::try_from(expected_column).unwrap()
        }),
        "case:\n{yaml}\nerror: {error}"
    );
}

fn with_backend(backend: &str) -> String {
    MINIMAL_CONFIG.replace("backend:\n  kind: memory\n", backend)
}

fn with_listener_lines(lines: &str) -> String {
    format!("{MINIMAL_CONFIG}{lines}")
}

fn unknown_key_cases_before_defaults() -> Vec<(String, &'static str)> {
    let redis = "backend:\n  kind: redis\n  redis:\n    url_env: U\n";
    vec![
        (
            format!("{MINIMAL_CONFIG}bogus: 1\n"),
            "unknown field `bogus`, expected one of cluster, node, backend, listeners, control, ops, responders, defaults, caps, groups, tenancy, metadata, auth, registry, quotas, crypto, observability, audit, housekeeping, sdk",
        ),
        (
            MINIMAL_CONFIG.replace("  name: test\n", "  name: test\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of name",
        ),
        (
            format!("{MINIMAL_CONFIG}node:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of drain_timeout, stream_drain_grace, shutdown_grace, ready_grace, admission_queue_bound, admission_max_in_flight",
        ),
        (
            with_backend("backend:\n  kind: memory\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of kind, redis, postgres",
        ),
        (
            with_backend(&format!("{redis}    bogus: 1\n")),
            "unknown field `bogus`, expected one of url, url_env, url_file, shards, mode, sentinel, tls, key_prefix, pool_size, pubsub_connections, command_timeout",
        ),
        (
            with_backend(&format!(
                "{redis}    sentinel:\n      master_name: m\n      nodes: [\"s:1\"]\n      bogus: 1\n"
            )),
            "unknown field `bogus`, expected one of master_name, nodes, password, password_env, password_file",
        ),
        (
            with_backend(&format!("{redis}    tls:\n      bogus: 1\n")),
            "unknown field `bogus`, expected one of enabled, ca_file, client_cert, insecure_skip_verify",
        ),
        (
            with_listener_lines("    bogus: 1\n"),
            "unknown field `bogus`, expected one of name, kind, bind, tls, expose, require_client_auth, accept_user_auth, serve_oauth, max_connections, max_concurrent_streams_per_connection, max_streams_per_user, keepalive, trusted_proxies, max_message_bytes, http",
        ),
        (
            with_listener_lines(
                "    tls:\n      cert_file: /c\n      key_file: /k\n      bogus: 1\n",
            ),
            "unknown field `bogus`, expected one of cert_file, key_file",
        ),
        (
            with_listener_lines("    keepalive:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of interval, timeout",
        ),
        (
            with_listener_lines("    http:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of sse_keepalive_interval, max_sync_wait, max_body_bytes, max_event_streams_per_user, body_read_timeout, cors",
        ),
        (
            with_listener_lines(
                "    http:\n      cors:\n        allowed_origins: []\n        bogus: 1\n",
            ),
            "unknown field `bogus`, expected one of allowed_origins, max_age",
        ),
        (
            format!("{MINIMAL_CONFIG}control:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of bind, public_url, ui, mcp, session, trusted_proxies",
        ),
        (
            format!("{MINIMAL_CONFIG}control:\n  ui:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of enabled",
        ),
        (
            format!("{MINIMAL_CONFIG}control:\n  mcp:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of enabled, allow_writes",
        ),
        (
            format!("{MINIMAL_CONFIG}control:\n  session:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of cookie_key, cookie_key_env, cookie_key_file, ttl",
        ),
        (
            format!("{MINIMAL_CONFIG}ops:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of bind",
        ),
        (
            format!("{MINIMAL_CONFIG}responders:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of lease_ttl, heartbeat_interval, max_registrations_per_session",
        ),
    ]
}

fn unknown_key_cases_from_defaults_to_metadata() -> Vec<(String, &'static str)> {
    vec![
        (
            format!("{MINIMAL_CONFIG}defaults:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of op_policy",
        ),
        (
            format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of dispatch, delivery, timeout, attempt_timeout, wait_for_responder, idempotency, retry, max_redeliveries, expose, group_selection, collect, stream, progress_interval, max_request_bytes, max_response_bytes, group_max_in_flight, result_retention, encrypt_payloads, inspectable, log_payloads, json_unknown_fields, forward_token",
        ),
        (
            format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    idempotency:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of window, scope, max_cached_result_bytes",
        ),
        (
            format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    retry:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of max_attempts, backoff, retry_on, prefer_different_responder",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}defaults:\n  op_policy:\n    retry:\n      backoff:\n        bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of initial, multiplier, max, jitter",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}defaults:\n  op_policy:\n    group_selection:\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of mode, preferred, target, prefer_instance_labels, prefer_instance_wait",
        ),
        (
            format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    collect:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of policy, quorum",
        ),
        (
            format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    stream:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of window_items, window_bytes, max_item_bytes, max_items, idle_timeout, validate_items",
        ),
        (
            format!("{MINIMAL_CONFIG}caps:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of max_timeout, max_attempt_timeout, max_wait_for_responder, max_retry_attempts, max_redeliveries, max_request_bytes, max_response_bytes, max_cached_result_bytes, max_dedup_window, max_result_retention, max_stream_window_items, max_stream_window_bytes, max_item_bytes, max_idle_timeout, max_capacity_per_session, max_group_max_in_flight",
        ),
        (
            format!("{MINIMAL_CONFIG}groups:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of overrides",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}groups:\n  overrides:\n    - ops: [\"a.*\"]\n      group: g\n      group_max_in_flight: 1\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of ops, group, group_max_in_flight",
        ),
        (
            format!("{MINIMAL_CONFIG}tenancy:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of tenant",
        ),
        (
            format!("{MINIMAL_CONFIG}metadata:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of allowed_prefixes, max_entries, max_total_bytes",
        ),
    ]
}

fn unknown_key_cases_from_auth_to_quotas() -> Vec<(String, &'static str)> {
    vec![
        (
            format!("{MINIMAL_CONFIG}auth:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of client, user, control, authz, cel, token_cache",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of issuer, token_endpoint, audience, token_ttl, token_rate_per_second, token_burst, signing_keys, signing_keys_env, signing_keys_file, federation, clients, clients_files",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    federation:\n      - name: k8s\n        issuer: https://k\n        audience: ostrel\n        client_id: claims.sub\n        bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of name, issuer, jwks_uri, jwks_ca_file, jwks_bearer_token_file, audience, condition, client_id, clock_skew",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of id, enabled, labels, methods",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        methods:\n          bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of federation, client_secret, private_key_jwt",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        methods:\n          client_secret:\n            hash: h\n            bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of hash, hash_env, hash_file",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        methods:\n          private_key_jwt:\n            jwks_uri: https://j\n            bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of jwks, jwks_uri",
        ),
        (
            format!("{MINIMAL_CONFIG}auth:\n  user:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of issuers, jwks",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  user:\n    issuers:\n      - name: kc\n        issuer: https://kc\n        audiences: [a]\n        bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of name, issuer, jwks_uri, audiences, algorithms, clock_skew, attributes, required_attributes",
        ),
        (
            format!("{MINIMAL_CONFIG}auth:\n  user:\n    jwks:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of refresh_interval, min_refetch_interval, fetch_timeout",
        ),
        (
            format!("{MINIMAL_CONFIG}auth:\n  control:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of issuers, roles, ui, cli",
        ),
        (
            format!("{MINIMAL_CONFIG}auth:\n  control:\n    roles:\n      bogus: 1\n"),
            "unknown field `bogus`, expected one of viewer, operator, admin",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  control:\n    ui:\n      issuer: corp\n      client_id: ui\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of issuer, client_id, client_secret, client_secret_env, client_secret_file, scopes, redirect_path",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}auth:\n  control:\n    cli:\n      issuer: corp\n      client_id: cli\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of issuer, client_id, scopes, audience",
        ),
        (
            format!("{MINIMAL_CONFIG}auth:\n  authz:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of default_call, default_serve, default_cancel",
        ),
        (
            format!("{MINIMAL_CONFIG}auth:\n  cel:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of max_expression_length, max_cost, eval_timeout",
        ),
        (
            format!("{MINIMAL_CONFIG}registry:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of retained_revisions, ownership",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}registry:\n  ownership:\n    - prefix: acme.\n      allow: \"true\"\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of prefix, allow",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}quotas:\n  - name: q\n    ops: [\"a.*\"]\n    kind: rate\n    key: tenant\n    bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of name, ops, kind, key, rate_per_second, burst, max_in_flight, mode",
        ),
    ]
}

fn unknown_key_cases_from_crypto_on() -> Vec<(String, &'static str)> {
    vec![
        (
            format!("{MINIMAL_CONFIG}crypto:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of payload_encryption",
        ),
        (
            format!("{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of provider, static, aws_kms, dek_rotation, dek_cache",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    static:\n      keys_env: K\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of keys, keys_env, keys_file",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    aws_kms:\n      key_id: alias/k\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of key_id, region, dek_scope, tenant_keys",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    dek_rotation:\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of max_age, max_uses",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    dek_cache:\n      bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of max_entries, ttl",
        ),
        (
            format!("{MINIMAL_CONFIG}observability:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of otlp, metrics, logs, trace_user_attributes, log_user_attributes",
        ),
        (
            format!(
                "{MINIMAL_CONFIG}observability:\n  otlp:\n    endpoint: http://o:4317\n    bogus: 1\n"
            ),
            "unknown field `bogus`, expected one of endpoint, protocol, headers, headers_env, headers_file, sample_ratio",
        ),
        (
            format!("{MINIMAL_CONFIG}observability:\n  metrics:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of exemplars, group_label",
        ),
        (
            format!("{MINIMAL_CONFIG}observability:\n  logs:\n    bogus: 1\n"),
            "unknown field `bogus`, expected one of include_tenant",
        ),
        (
            format!("{MINIMAL_CONFIG}audit:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of store_in_backend, retention",
        ),
        (
            format!("{MINIMAL_CONFIG}housekeeping:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of reaper_interval, reaper_batch, sweep_interval, sweep_batch, poll_interval, contracts_poll_interval, dispatch_grace, wait_recheck_interval, stop_grace, claim_grace, invoke_keepalive_interval, local_group_weight",
        ),
        (
            format!("{MINIMAL_CONFIG}sdk:\n  bogus: 1\n"),
            "unknown field `bogus`, expected one of supported_minor_window",
        ),
    ]
}

#[test]
fn unknown_keys_are_rejected_at_every_nesting_level() {
    for (case, expected_message) in unknown_key_cases_before_defaults()
        .iter()
        .chain(&unknown_key_cases_from_defaults_to_metadata())
        .chain(&unknown_key_cases_from_auth_to_quotas())
        .chain(&unknown_key_cases_from_crypto_on())
    {
        assert_unknown_key_rejected(case, expected_message);
    }
}

#[test]
fn compound_durations_are_accepted() {
    let config =
        parse_with("node:\n  drain_timeout: 1h30m\n  stream_drain_grace: 250ms\n").unwrap();
    assert_eq!(config.node.drain_timeout, ConfigDuration::from_mins(90));
    assert_eq!(
        config.node.stream_drain_grace,
        ConfigDuration::from_millis(250)
    );
}

#[test]
fn duration_with_space_between_components_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: 1h 30m\n").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"1h 30m\", expected a duration such as \"30s\" (unexpected character ' ' in duration `1h 30m`; write components such as \"1h30m\" without spaces, signs or fractions)"
    );
    assert_eq!(
        error.message(),
        "invalid value: string \"1h 30m\", expected a duration such as \"30s\" (unexpected character ' ' in duration `1h 30m`; write components such as \"1h30m\" without spaces, signs or fractions)"
    );
    assert_eq!(
        error.location(),
        Some(Location {
            line: 10,
            column: 3
        })
    );
}

#[test]
fn duration_without_unit_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: \"30\"\n").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"30\", expected a duration such as \"30s\" (duration `30` has no unit; use ms, s, m, h or d, as in \"30s\")"
    );
    assert_eq!(
        error.location(),
        Some(Location {
            line: 10,
            column: 3
        })
    );
}

#[test]
fn duration_as_yaml_integer_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: 30\n").unwrap_err();
    assert_eq!(
        error.location(),
        Some(Location {
            line: 10,
            column: 3
        })
    );
}

#[test]
fn negative_duration_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: -5s\n").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"-5s\", expected a duration such as \"30s\" (unexpected character '-' in duration `-5s`; write components such as \"1h30m\" without spaces, signs or fractions)"
    );
}

#[test]
fn duration_with_unknown_unit_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: 30 fortnights\n").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"30 fortnights\", expected a duration such as \"30s\" (unexpected character ' ' in duration `30 fortnights`; write components such as \"1h30m\" without spaces, signs or fractions)"
    );
}

#[test]
fn secret_references_lists_every_configured_reference_with_its_key() {
    let config = ClusterConfig::from_yaml(
        "\
cluster: { name: t }
backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
    sentinel: { master_name: m, nodes: [\"s:1\"], password_file: /run/sentinel }
    tls: { enabled: true, client_cert: { cert_file: /etc/client.pem, key_file: /run/client-key } }
listeners: []
control:
  session: { cookie_key_env: OSTREL_COOKIE_KEY }
auth:
  client:
    issuer: https://i
    signing_keys_file: /run/signing
    clients:
      - id: inline-hash
        methods: { client_secret: { hash: \"$argon2id$v=19$m=19456,t=2,p=1$x$y\" } }
      - id: referenced-hash
        methods: { client_secret: { hash_env: OSTREL_LEGACY_HASH } }
  control:
    ui: { issuer: corp, client_id: ui, client_secret_env: OSTREL_UI_CLIENT_SECRET }
crypto:
  payload_encryption:
    static: { keys_env: OSTREL_PAYLOAD_KEYS }
observability:
  otlp: { endpoint: http://o:4317, headers_file: /run/otlp-headers }
",
    )
    .unwrap();
    let listed: Vec<(String, SecretRef)> = config
        .secret_references()
        .into_iter()
        .map(|named| (named.key, named.reference.clone()))
        .collect();
    assert_eq!(
        listed,
        vec![
            (
                "backend.redis.url".to_owned(),
                SecretRef::Env("OSTREL_REDIS_URL".to_owned())
            ),
            (
                "backend.redis.sentinel.password".to_owned(),
                SecretRef::File(PathBuf::from("/run/sentinel"))
            ),
            (
                "backend.redis.tls.client_cert.key".to_owned(),
                SecretRef::File(PathBuf::from("/run/client-key"))
            ),
            (
                "control.session.cookie_key".to_owned(),
                SecretRef::Env("OSTREL_COOKIE_KEY".to_owned())
            ),
            (
                "auth.client.signing_keys".to_owned(),
                SecretRef::File(PathBuf::from("/run/signing"))
            ),
            (
                "auth.client.clients[1].methods.client_secret.hash".to_owned(),
                SecretRef::Env("OSTREL_LEGACY_HASH".to_owned())
            ),
            (
                "auth.control.ui.client_secret".to_owned(),
                SecretRef::Env("OSTREL_UI_CLIENT_SECRET".to_owned())
            ),
            (
                "crypto.payload_encryption.static.keys".to_owned(),
                SecretRef::Env("OSTREL_PAYLOAD_KEYS".to_owned())
            ),
            (
                "observability.otlp.headers".to_owned(),
                SecretRef::File(PathBuf::from("/run/otlp-headers"))
            ),
        ]
    );
}

#[test]
fn secret_references_is_empty_without_secrets() {
    let config = ClusterConfig::from_yaml(MINIMAL_CONFIG).unwrap();
    assert_eq!(config.secret_references(), []);
}

#[test]
fn secret_references_name_the_postgres_url_the_listen_url_and_the_client_key() {
    let config = ClusterConfig::from_yaml(
        "\
cluster: { name: t }
backend:
  kind: postgres
  postgres:
    url_env: OSTREL_POSTGRES_URL
    tls: { enabled: true, client_cert: { cert_file: /etc/client.pem, key_env: OSTREL_POSTGRES_KEY } }
    notifications: { url_file: /run/listen-url }
listeners: []
",
    )
    .unwrap();
    let listed: Vec<(String, SecretRef)> = config
        .secret_references()
        .into_iter()
        .map(|named| (named.key, named.reference.clone()))
        .collect();
    assert_eq!(
        listed,
        vec![
            (
                "backend.postgres.url".to_owned(),
                SecretRef::Env("OSTREL_POSTGRES_URL".to_owned())
            ),
            (
                "backend.postgres.tls.client_cert.key".to_owned(),
                SecretRef::Env("OSTREL_POSTGRES_KEY".to_owned())
            ),
            (
                "backend.postgres.notifications.url".to_owned(),
                SecretRef::File(PathBuf::from("/run/listen-url"))
            ),
        ]
    );
}

#[test]
fn secret_references_hold_no_postgres_listen_url_when_none_is_set() {
    let config = ClusterConfig::from_yaml(
        "cluster: { name: t }\nbackend:\n  kind: postgres\n  postgres:\n    url_file: /run/url\nlisteners: []\n",
    )
    .unwrap();
    let keys: Vec<String> = config
        .secret_references()
        .into_iter()
        .map(|named| named.key)
        .collect();
    assert_eq!(keys, ["backend.postgres.url"]);
}

#[test]
fn secret_references_name_each_shard_by_its_place_in_the_list() {
    let mut config = crate::test_support::valid_config();
    config.backend.kind = BackendKind::Redis;
    config.backend.redis = Some(crate::test_support::parse_section(
        "shards:\n  - url_env: A\n  - url_file: /run/b\n",
    ));
    let keys: Vec<String> = config
        .secret_references()
        .into_iter()
        .map(|named| named.key)
        .filter(|key| key.starts_with("backend.redis"))
        .collect();
    assert_eq!(
        keys,
        ["backend.redis.shards[0].url", "backend.redis.shards[1].url"]
    );
}

#[test]
fn secret_references_name_the_secrets_a_shard_sets_for_itself() {
    let mut config = crate::test_support::valid_config();
    config.backend.kind = BackendKind::Redis;
    config.backend.redis = Some(crate::test_support::parse_section(
        "shards:\n  - url_env: A\n  - url_env: B\n    mode: sentinel\n    sentinel: { master_name: m, nodes: [\"s:26379\"], password_env: SP }\n    tls: { enabled: true, client_cert: { cert_file: /c.pem, key_env: CK } }\n",
    ));
    let keys: Vec<String> = config
        .secret_references()
        .into_iter()
        .map(|named| named.key)
        .filter(|key| key.starts_with("backend.redis"))
        .collect();
    assert_eq!(
        keys,
        [
            "backend.redis.shards[0].url",
            "backend.redis.shards[1].url",
            "backend.redis.shards[1].sentinel.password",
            "backend.redis.shards[1].tls.client_cert.key",
        ]
    );
}
