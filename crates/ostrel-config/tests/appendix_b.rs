//! The spec's annotated example config must always load.

use std::path::{Path, PathBuf};

use ostrel_config::{
    BackendKind, ByteSize, CelExpression, ClusterConfig, ConfigDuration, DekScope, KeyProviderKind,
    ListenerKind, LoadError, OtlpProtocol, QuotaKind, RedisEndpoint, RedisMode, SecretRef,
    load_cluster_config,
};

fn appendix_b_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/b-example-config.md")
}

fn appendix_b_example(nth: usize) -> Result<ClusterConfig, Box<dyn std::error::Error>> {
    let markdown = std::fs::read_to_string(appendix_b_path())?;
    let yaml = markdown
        .split("```yaml\n")
        .nth(nth)
        .and_then(|rest| rest.split("```").next())
        .ok_or("Appendix B is missing a yaml block")?;
    Ok(ClusterConfig::from_yaml(yaml)?)
}

fn appendix_b() -> Result<ClusterConfig, Box<dyn std::error::Error>> {
    appendix_b_example(1)
}

#[test]
fn appendix_b_parses() {
    let config = appendix_b().unwrap();
    assert_eq!(config.cluster.name, "prod-eu");
}

#[test]
fn appendix_b_passes_structural_validation() {
    assert_eq!(appendix_b().unwrap().validate(), Ok(()));
}

#[test]
fn appendix_b_second_example_is_postgres_with_a_direct_listen_url() {
    let config = appendix_b_example(2).unwrap();
    assert_eq!(config.validate(), Ok(()));
    assert_eq!(config.backend.kind, BackendKind::Postgres);
    let postgres = config.backend.postgres.expect("postgres section");
    assert_eq!(
        postgres.url,
        SecretRef::Env("OSTREL_POSTGRES_URL".to_owned())
    );
    assert_eq!(postgres.schema, "ostrel");
    assert!(postgres.tls.enabled);
    assert_eq!(
        postgres.tls.ca_file,
        Some(PathBuf::from("/etc/ostrel/postgres-ca.pem"))
    );
    assert!(postgres.notifications.enabled);
    assert_eq!(
        postgres.notifications.url,
        Some(SecretRef::Env("OSTREL_POSTGRES_LISTEN_URL".to_owned()))
    );
    assert_eq!(postgres.notifications.connections(), 2);
}

#[test]
fn appendix_b_backend_is_sentinel_redis_with_tls() {
    let config = appendix_b().unwrap();
    assert_eq!(config.backend.kind, BackendKind::Redis);
    let redis = config.backend.redis.expect("redis section");
    assert_eq!(
        redis.endpoints,
        vec![RedisEndpoint::new(SecretRef::Env(
            "OSTREL_REDIS_URL".to_owned()
        ))]
    );
    assert_eq!(redis.mode, RedisMode::Sentinel);
    let sentinel = redis.sentinel.expect("sentinel section");
    assert_eq!(sentinel.master_name, "ostrel");
    assert_eq!(sentinel.nodes.len(), 3);
    assert!(redis.tls.enabled);
    assert_eq!(
        redis.tls.ca_file,
        Some(PathBuf::from("/etc/ostrel/redis-ca.pem"))
    );
    assert_eq!(redis.key_prefix.as_str(), "ostrel:");
}

#[test]
fn appendix_b_listeners() {
    let config = appendix_b().unwrap();
    let [internal, public] = config.listeners.as_slice() else {
        panic!("two listeners")
    };
    assert_eq!(
        (internal.name.as_str(), internal.kind),
        ("internal", ListenerKind::Grpc)
    );
    assert!(internal.serves_oauth());
    assert_eq!(
        (public.name.as_str(), public.kind),
        ("public", ListenerKind::Http)
    );
    assert_eq!(public.expose, ["public"]);
    assert!(!public.require_client_auth);
    assert_eq!(
        public.http.as_ref().map(|http| http.max_sync_wait),
        Some(ConfigDuration::from_secs(30))
    );
}

#[test]
fn appendix_b_control_and_responders() {
    let config = appendix_b().unwrap();
    assert_eq!(
        config.control.public_url.as_deref(),
        Some("https://ostrel-control.internal.acme.com")
    );
    assert_eq!(
        config.control.session.cookie_key,
        Some(SecretRef::Env("OSTREL_COOKIE_KEY".to_owned()))
    );
    assert!(config.control.mcp.enabled);
    assert!(!config.control.mcp.allow_writes);
    assert_eq!(
        config.responders.heartbeat_interval,
        ConfigDuration::from_secs(10)
    );
}

#[test]
fn appendix_b_defaults_caps_and_groups() {
    let config = appendix_b().unwrap();
    assert_eq!(
        config.defaults.op_policy.timeout,
        Some(ConfigDuration::from_secs(30))
    );
    assert_eq!(config.defaults.op_policy.stream.window_items, Some(64));
    assert_eq!(config.caps.max_capacity_per_session, 256);
    assert_eq!(config.caps.max_request_bytes, ByteSize::from_mib(16));
    assert_eq!(config.groups.overrides[0].group_max_in_flight, 40);
}

#[test]
fn appendix_b_auth() {
    let config = appendix_b().unwrap();
    let client = config.auth.client.as_ref().expect("client auth");
    assert_eq!(client.audience(&config.cluster.name), "ostrel-prod");
    assert_eq!(
        client.signing_keys,
        SecretRef::Env("OSTREL_SIGNING_KEYS".to_owned())
    );
    assert_eq!(
        client.federation[0].client_id,
        CelExpression::new("claims.sub")
    );
    assert_eq!(client.clients_files, ["/etc/ostrel/clients/*.yaml"]);
    let user = config.auth.user.as_ref().expect("user auth");
    assert_eq!(user.issuers[0].required_attributes, ["subject"]);
    let control = config.auth.control.as_ref().expect("control auth");
    assert_eq!(control.issuers.len(), 2);
    assert_eq!(
        control.roles.admin,
        Some(CelExpression::new(
            "has(control.groups) && 'ostrel-admins' in control.groups"
        ))
    );
    let ui = control.ui.as_ref().expect("ui login");
    assert_eq!(
        ui.client_secret,
        Some(SecretRef::Env("OSTREL_UI_CLIENT_SECRET".to_owned()))
    );
    assert_eq!(
        control.cli.as_ref().map(|cli| cli.client_id.as_str()),
        Some("ostrel-cli")
    );
    assert_eq!(config.auth.authz.default_call, CelExpression::new("false"));
}

#[test]
fn appendix_b_registry_quotas_crypto_and_observability() {
    let config = appendix_b().unwrap();
    assert_eq!(config.registry.ownership[0].prefix, "acme.orders.");
    assert_eq!(config.quotas[0].kind, QuotaKind::Rate);
    assert_eq!(config.quotas[0].burst, Some(400));
    let encryption = &config.crypto.payload_encryption;
    assert_eq!(encryption.provider, KeyProviderKind::AwsKms);
    assert_eq!(
        encryption.aws_kms.as_ref().map(|kms| kms.dek_scope),
        Some(DekScope::TenantOp)
    );
    let otlp = config.observability.otlp.as_ref().expect("otlp");
    assert_eq!(otlp.protocol, OtlpProtocol::Grpc);
}

#[test]
fn appendix_b_references_its_four_secrets() {
    let config = appendix_b().unwrap();
    let keys: Vec<String> = config
        .secret_references()
        .into_iter()
        .map(|named| named.key)
        .collect();
    assert_eq!(
        keys,
        [
            "backend.redis.url",
            "control.session.cookie_key",
            "auth.client.signing_keys",
            "auth.control.ui.client_secret"
        ]
    );
}

#[test]
fn load_reads_and_parses_a_config_file() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minimal.yaml");
    let config = load_cluster_config(&fixture).unwrap();
    assert_eq!(config.cluster.name, "fixture");
}

#[test]
fn load_reports_missing_file() {
    let path = Path::new("/nonexistent/ostrel/ostrel.yaml");
    let error = load_cluster_config(path).unwrap_err();
    assert_eq!(
        error,
        LoadError::Read {
            path: path.to_owned(),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        }
    );
}

#[test]
fn load_reports_invalid_file_with_its_path_and_location() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/unknown-key.yaml");
    let error = load_cluster_config(&fixture).unwrap_err();
    let LoadError::Invalid { path, source } = &error else {
        panic!("expected Invalid, got {error:?}")
    };
    assert_eq!(path, &fixture);
    assert_eq!(
        source.location(),
        Some(ostrel_config::Location { line: 4, column: 3 })
    );
    assert_eq!(
        error.to_string(),
        format!(
            "invalid config file `{}`: line 4, column 3: unknown field `knd`, expected one of kind, redis, postgres",
            fixture.display()
        )
    );
}

#[test]
fn load_reports_every_structural_violation_with_the_path() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/structural-violations.yaml");
    let error = load_cluster_config(&fixture).unwrap_err();
    let LoadError::Violations { path, violations } = &error else {
        panic!("expected Violations, got {error:?}")
    };
    assert_eq!(path, &fixture);
    let keys: Vec<&str> = violations
        .violations()
        .iter()
        .map(ostrel_config::Violation::key)
        .collect();
    assert_eq!(keys, ["backend.redis", "listeners"]);
    assert_eq!(
        error.to_string(),
        format!(
            "config file `{}` breaks structural rules: 2 structural violations in the cluster config:\n\
             \x20 `backend.redis`: required when `backend.kind` is redis\n\
             \x20 `listeners`: must not be empty",
            fixture.display()
        )
    );
}
