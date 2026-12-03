use crate::ConfigDuration;
use std::path::PathBuf;

use super::*;
use crate::test_support::{MINIMAL_CONFIG, parse_with};
use crate::{BackendKind, ListenerKind, Location, SecretRef};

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
    assert!(
        error.message().contains("missing field `cluster`"),
        "{error}"
    );
}

#[test]
fn missing_cluster_name_is_rejected() {
    let error = ClusterConfig::from_yaml("cluster: {}\nbackend: { kind: memory }\nlisteners: []\n")
        .unwrap_err();
    assert!(error.message().contains("missing field `name`"), "{error}");
}

#[test]
fn missing_backend_section_is_rejected() {
    let error = ClusterConfig::from_yaml("cluster: { name: t }\nlisteners: []\n").unwrap_err();
    assert!(
        error.message().contains("missing field `backend`"),
        "{error}"
    );
}

#[test]
fn missing_backend_kind_is_rejected() {
    let error =
        ClusterConfig::from_yaml("cluster: { name: t }\nbackend: {}\nlisteners: []\n").unwrap_err();
    assert!(error.message().contains("missing field `kind`"), "{error}");
}

#[test]
fn missing_listeners_section_is_rejected() {
    let error =
        ClusterConfig::from_yaml("cluster: { name: t }\nbackend: { kind: memory }\n").unwrap_err();
    assert!(
        error.message().contains("missing field `listeners`"),
        "{error}"
    );
}

#[test]
fn empty_document_is_rejected() {
    assert!(ClusterConfig::from_yaml("").is_err());
}

fn assert_unknown_key_rejected(yaml: &str) {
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
    assert!(
        error.message().contains("unknown field `bogus`"),
        "case:\n{yaml}\nerror: {error}"
    );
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

fn unknown_key_cases_outside_auth() -> Vec<String> {
    let redis = "backend:\n  kind: redis\n  redis:\n    url_env: U\n";
    vec![
        format!("{MINIMAL_CONFIG}bogus: 1\n"),
        MINIMAL_CONFIG.replace("  name: test\n", "  name: test\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}node:\n  bogus: 1\n"),
        with_backend("backend:\n  kind: memory\n  bogus: 1\n"),
        with_backend(&format!("{redis}    bogus: 1\n")),
        with_backend(&format!(
            "{redis}    sentinel:\n      master_name: m\n      nodes: [\"s:1\"]\n      bogus: 1\n"
        )),
        with_backend(&format!("{redis}    tls:\n      bogus: 1\n")),
        with_listener_lines("    bogus: 1\n"),
        with_listener_lines("    tls:\n      cert_file: /c\n      key_file: /k\n      bogus: 1\n"),
        with_listener_lines("    keepalive:\n      bogus: 1\n"),
        with_listener_lines("    http:\n      bogus: 1\n"),
        with_listener_lines(
            "    http:\n      cors:\n        allowed_origins: []\n        bogus: 1\n",
        ),
        format!("{MINIMAL_CONFIG}control:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}control:\n  ui:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}control:\n  mcp:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}control:\n  session:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}ops:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}responders:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}defaults:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    idempotency:\n      bogus: 1\n"),
        format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    retry:\n      bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}defaults:\n  op_policy:\n    retry:\n      backoff:\n        bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    group_selection:\n      bogus: 1\n"),
        format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    collect:\n      bogus: 1\n"),
        format!("{MINIMAL_CONFIG}defaults:\n  op_policy:\n    stream:\n      bogus: 1\n"),
        format!("{MINIMAL_CONFIG}caps:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}groups:\n  bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}groups:\n  overrides:\n    - ops: [\"a.*\"]\n      group: g\n      group_max_in_flight: 1\n      bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}tenancy:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}metadata:\n  bogus: 1\n"),
    ]
}

fn unknown_key_cases_from_auth_on() -> Vec<String> {
    vec![
        format!("{MINIMAL_CONFIG}auth:\n  bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    federation:\n      - name: k8s\n        issuer: https://k\n        audience: ostrel\n        client_id: claims.sub\n        bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        methods:\n          bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        methods:\n          client_secret:\n            hash: h\n            bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}auth:\n  client:\n    issuer: https://i\n    signing_keys_env: K\n    clients:\n      - id: c\n        methods:\n          private_key_jwt:\n            jwks_uri: https://j\n            bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}auth:\n  user:\n    bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}auth:\n  user:\n    issuers:\n      - name: kc\n        issuer: https://kc\n        audiences: [a]\n        bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}auth:\n  user:\n    jwks:\n      bogus: 1\n"),
        format!("{MINIMAL_CONFIG}auth:\n  control:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}auth:\n  control:\n    roles:\n      bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}auth:\n  control:\n    ui:\n      issuer: corp\n      client_id: ui\n      bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}auth:\n  control:\n    cli:\n      issuer: corp\n      client_id: cli\n      bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}auth:\n  authz:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}auth:\n  cel:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}registry:\n  bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}registry:\n  ownership:\n    - prefix: acme.\n      allow: \"true\"\n      bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}quotas:\n  - name: q\n    ops: [\"a.*\"]\n    kind: rate\n    key: tenant\n    bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}crypto:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    static:\n      keys_env: K\n      bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    aws_kms:\n      key_id: alias/k\n      bogus: 1\n"
        ),
        format!(
            "{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    dek_rotation:\n      bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}crypto:\n  payload_encryption:\n    dek_cache:\n      bogus: 1\n"),
        format!("{MINIMAL_CONFIG}observability:\n  bogus: 1\n"),
        format!(
            "{MINIMAL_CONFIG}observability:\n  otlp:\n    endpoint: http://o:4317\n    bogus: 1\n"
        ),
        format!("{MINIMAL_CONFIG}observability:\n  metrics:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}observability:\n  logs:\n    bogus: 1\n"),
        format!("{MINIMAL_CONFIG}audit:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}housekeeping:\n  bogus: 1\n"),
        format!("{MINIMAL_CONFIG}sdk:\n  bogus: 1\n"),
    ]
}

#[test]
fn unknown_keys_are_rejected_at_every_nesting_level() {
    for case in unknown_key_cases_outside_auth()
        .iter()
        .chain(&unknown_key_cases_from_auth_on())
    {
        assert_unknown_key_rejected(case);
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
    assert!(error.message().contains("expected a duration"), "{error}");
    assert!(
        error
            .message()
            .contains("unexpected character ' ' in duration `1h 30m`"),
        "{error}"
    );
    assert_eq!(error.location().map(|l| l.line), Some(10), "{error}");
}

#[test]
fn duration_without_unit_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: \"30\"\n").unwrap_err();
    assert!(error.message().contains("expected a duration"), "{error}");
    assert_eq!(error.location().map(|l| l.line), Some(10));
}

#[test]
fn duration_as_yaml_integer_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: 30\n").unwrap_err();
    assert_eq!(error.location().map(|l| l.line), Some(10), "{error}");
}

#[test]
fn negative_duration_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: -5s\n").unwrap_err();
    assert!(error.message().contains("expected a duration"), "{error}");
}

#[test]
fn duration_with_unknown_unit_is_rejected() {
    let error = parse_with("node:\n  drain_timeout: 30 fortnights\n").unwrap_err();
    assert!(error.message().contains("expected a duration"), "{error}");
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
