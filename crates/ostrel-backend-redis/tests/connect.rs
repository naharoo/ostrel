//! A node's use of the Redis Backend through the public API: settings from config, connect over plain text or
//! TLS, migrate, layout check.

mod support;

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION, LayoutCheckError, check_layout};
use ostrel_backend_redis::{CertificateProblem, ConnectError, RedisBackend, RedisSettings};
use ostrel_config::{
    BackendClientCertConfig, BackendTlsConfig, ConfigDuration, KeyPrefix, RedisConfig,
    RedisEndpoint, RedisMode, SecretRef, SecretSource, SentinelConfig,
};
use rcgen::date_time_ymd;
use support::{Issued, Pki, Server, certificate_for};
use testcontainers::core::IntoContainerPort;
use testcontainers::{ContainerAsync, GenericImage};

const CA_FILE: &str = "/etc/ostrel/redis-ca.pem";
const CLIENT_CERT_FILE: &str = "/etc/ostrel/redis-client.pem";
const CLIENT_KEY_FILE: &str = "/run/secrets/redis-client.key";
const SENTINEL_PORT: u16 = 26379;
const MASTER_NAME: &str = "ostrel-primary";

fn config() -> RedisConfig {
    RedisConfig {
        endpoints: vec![RedisEndpoint::new(SecretRef::Env(
            "OSTREL_REDIS_URL".to_owned(),
        ))],
        mode: RedisMode::Standalone,
        sentinel: None,
        tls: BackendTlsConfig::default(),
        key_prefix: KeyPrefix::default(),
        pool_size: 4,
        pubsub_connections: 1,
        command_timeout: ConfigDuration::from_secs(600),
    }
}

fn trusting_the_ca() -> BackendTlsConfig {
    BackendTlsConfig {
        enabled: true,
        ca_file: Some(PathBuf::from(CA_FILE)),
        ..BackendTlsConfig::default()
    }
}

fn with_tls(tls: BackendTlsConfig) -> RedisConfig {
    RedisConfig { tls, ..config() }
}

/// Settings as a node reads them: the URL from `OSTREL_REDIS_URL`, every file from `files`.
fn settings(
    config: &RedisConfig,
    url: &str,
    files: &[(&str, &str)],
) -> Result<RedisSettings, BoxError> {
    let env_var = |name: &str| (name == "OSTREL_REDIS_URL").then(|| OsString::from(url));
    let read_file = |path: &Path| {
        files
            .iter()
            .find(|(name, _)| Path::new(name) == path)
            .map(|(_, contents)| contents.as_bytes().to_vec())
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    };
    Ok(RedisSettings::from_config(
        config,
        &SecretSource {
            env_var: &env_var,
            read_file: &read_file,
        },
    )?)
}

async fn connects_migrates_and_passes_the_layout_check(
    settings: RedisSettings,
) -> Result<(), BoxError> {
    let backend = RedisBackend::connect(settings).await?;
    let before_migrate = check_layout(backend.layout_version().await?);
    backend.migrate(LAYOUT_VERSION).await?;
    let after_migrate = check_layout(backend.layout_version().await?);

    assert_eq!(before_migrate, Err(LayoutCheckError::NotMigrated));
    assert_eq!(after_migrate, Ok(()));
    Ok(())
}

async fn a_node_connects_migrates_and_passes_the_layout_check(
    server: Server,
) -> Result<(), BoxError> {
    let running = server.start().await?;

    connects_migrates_and_passes_the_layout_check(settings(&config(), &running.url, &[])?).await
}

async fn backend_time_does_not_go_back(server: Server) -> Result<(), BoxError> {
    let running = server.start().await?;
    let backend = RedisBackend::connect(running.settings("ostrel:")?).await?;

    let first = backend.now().await?;
    let second = backend.now().await?;

    assert!(first <= second, "{first} <= {second}");
    Ok(())
}

fn trusted(pki: &Pki) -> impl FnOnce(&[String]) -> Result<Issued, BoxError> + '_ {
    move |names| pki.issue(&certificate_for(names)?)
}

async fn a_node_connects_over_tls_trusting_the_configured_ca(
    server: Server,
) -> Result<(), BoxError> {
    let pki = Pki::new()?;
    let running = server.start_tls(&pki, trusted(&pki), None).await?;
    let ca_pem = pki.ca_pem();

    connects_migrates_and_passes_the_layout_check(settings(
        &with_tls(trusting_the_ca()),
        &running.url,
        &[(CA_FILE, &ca_pem)],
    )?)
    .await
}

async fn a_node_presents_its_client_certificate(server: Server) -> Result<(), BoxError> {
    let pki = Pki::new()?;
    let clients = Pki::new()?;
    let running = server
        .start_tls(&pki, trusted(&pki), Some(&clients))
        .await?;
    let ca_pem = pki.ca_pem();
    let client = clients.issue(&certificate_for(&["ostrel-node".to_owned()])?)?;
    let tls = BackendTlsConfig {
        client_cert: Some(BackendClientCertConfig {
            cert_file: PathBuf::from(CLIENT_CERT_FILE),
            key: SecretRef::File(PathBuf::from(CLIENT_KEY_FILE)),
        }),
        ..trusting_the_ca()
    };

    connects_migrates_and_passes_the_layout_check(settings(
        &with_tls(tls),
        &running.url,
        &[
            (CA_FILE, &ca_pem),
            (CLIENT_CERT_FILE, &client.cert_pem),
            (CLIENT_KEY_FILE, &client.key_pem),
        ],
    )?)
    .await
}

/// Connects to a TLS Redis whose certificate `certificate` issues, trusting only `trusted_ca`.
async fn connect_over_tls(
    trusted_ca: &Pki,
    server_ca: &Pki,
    certificate: impl FnOnce(&[String]) -> Result<Issued, BoxError>,
) -> Result<ConnectError, BoxError> {
    let running = Server::Redis
        .start_tls(server_ca, certificate, None)
        .await?;
    let ca_pem = trusted_ca.ca_pem();
    let settings = settings(
        &with_tls(trusting_the_ca()),
        &running.url,
        &[(CA_FILE, &ca_pem)],
    )?;

    match RedisBackend::connect(settings).await {
        Ok(_) => Err("the node connected".into()),
        Err(error) => Ok(error),
    }
}

fn rejected_problem(error: &ConnectError) -> Result<CertificateProblem, String> {
    let ConnectError::ServerCertificateRejected { problem, .. } = error else {
        return Err(format!(
            "expected the server certificate to be rejected, got {error:?}"
        ));
    };
    Ok(*problem)
}

#[tokio::test]
async fn a_node_connects_migrates_and_passes_the_layout_check_on_redis() {
    a_node_connects_migrates_and_passes_the_layout_check(Server::Redis)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_node_connects_migrates_and_passes_the_layout_check_on_valkey() {
    a_node_connects_migrates_and_passes_the_layout_check(Server::Valkey)
        .await
        .unwrap();
}

#[tokio::test]
async fn backend_time_does_not_go_back_on_redis() {
    backend_time_does_not_go_back(Server::Redis).await.unwrap();
}

#[tokio::test]
async fn backend_time_does_not_go_back_on_valkey() {
    backend_time_does_not_go_back(Server::Valkey).await.unwrap();
}

#[tokio::test]
async fn a_node_connects_over_tls_trusting_the_configured_ca_on_redis() {
    a_node_connects_over_tls_trusting_the_configured_ca(Server::Redis)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_node_connects_over_tls_trusting_the_configured_ca_on_valkey() {
    a_node_connects_over_tls_trusting_the_configured_ca(Server::Valkey)
        .await
        .unwrap();
}

#[tokio::test]
async fn enabled_tls_secures_a_redis_url() {
    let pki = Pki::new().unwrap();
    let running = Server::Redis
        .start_tls(&pki, trusted(&pki), None)
        .await
        .unwrap();
    let plain_url = running.url.replacen("rediss://", "redis://", 1);
    let ca_pem = pki.ca_pem();

    connects_migrates_and_passes_the_layout_check(
        settings(
            &with_tls(trusting_the_ca()),
            &plain_url,
            &[(CA_FILE, &ca_pem)],
        )
        .unwrap(),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_node_presents_its_client_certificate_on_redis() {
    a_node_presents_its_client_certificate(Server::Redis)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_node_presents_its_client_certificate_on_valkey() {
    a_node_presents_its_client_certificate(Server::Valkey)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_server_that_requires_a_client_certificate_refuses_a_node_without_one() {
    let pki = Pki::new().unwrap();
    let clients = Pki::new().unwrap();
    let running = Server::Redis
        .start_tls(&pki, trusted(&pki), Some(&clients))
        .await
        .unwrap();
    let ca_pem = pki.ca_pem();
    let settings = settings(
        &with_tls(trusting_the_ca()),
        &running.url,
        &[(CA_FILE, &ca_pem)],
    )
    .unwrap();

    let error = RedisBackend::connect(settings).await.err().unwrap();

    let ConnectError::TlsHandshakeFailed { source } = &error else {
        panic!("expected the TLS handshake to fail, got {error:?}");
    };
    assert!(source.is_io_error(), "{source}");
}

#[tokio::test]
async fn an_untrusted_server_certificate_refuses_the_start() {
    let trusted_ca = Pki::new().unwrap();
    let unknown_ca = Pki::new().unwrap();

    let error = connect_over_tls(&trusted_ca, &unknown_ca, trusted(&unknown_ca))
        .await
        .unwrap();

    assert_eq!(
        rejected_problem(&error),
        Ok(CertificateProblem::UnknownIssuer)
    );
}

#[tokio::test]
async fn an_expired_server_certificate_refuses_the_start() {
    let pki = Pki::new().unwrap();
    let expired = |names: &[String]| {
        let mut params = certificate_for(names)?;
        params.not_before = date_time_ymd(2000, 1, 1);
        params.not_after = date_time_ymd(2001, 1, 1);
        pki.issue(&params)
    };

    let error = connect_over_tls(&pki, &pki, expired).await.unwrap();

    assert_eq!(rejected_problem(&error), Ok(CertificateProblem::Expired));
}

#[tokio::test]
async fn a_server_certificate_for_another_host_refuses_the_start() {
    let pki = Pki::new().unwrap();
    let elsewhere =
        |_: &[String]| pki.issue(&certificate_for(&["redis.elsewhere.test".to_owned()])?);

    let error = connect_over_tls(&pki, &pki, elsewhere).await.unwrap();

    assert_eq!(
        rejected_problem(&error),
        Ok(CertificateProblem::WrongHostname)
    );
}

/// A plain-text server never answers a TLS handshake, so only the command timeout, set short here, ends it.
#[tokio::test]
async fn a_plain_text_server_refuses_the_start() {
    let running = Server::Redis.start().await.unwrap();
    let tls_url = running.url.replacen("redis://", "rediss://", 1);
    let pki = Pki::new().unwrap();
    let ca_pem = pki.ca_pem();
    let settings = settings(
        &RedisConfig {
            command_timeout: ConfigDuration::from_millis(100),
            ..with_tls(trusting_the_ca())
        },
        &tls_url,
        &[(CA_FILE, &ca_pem)],
    )
    .unwrap();

    let error = RedisBackend::connect(settings).await.err().unwrap();

    let ConnectError::Unreachable { source } = &error else {
        panic!("expected Redis to be unreachable, got {error:?}");
    };
    assert!(source.is_timeout(), "{source}");
}

#[tokio::test]
async fn insecure_skip_verify_connects_to_an_untrusted_server() {
    let unknown_ca = Pki::new().unwrap();
    let running = Server::Redis
        .start_tls(&unknown_ca, trusted(&unknown_ca), None)
        .await
        .unwrap();
    let tls = BackendTlsConfig {
        enabled: true,
        insecure_skip_verify: true,
        ..BackendTlsConfig::default()
    };

    connects_migrates_and_passes_the_layout_check(
        settings(&with_tls(tls), &running.url, &[]).unwrap(),
    )
    .await
    .unwrap();
}

/// A Sentinel serving TLS that monitors the primary at `primary_address` on the Docker bridge.
async fn start_sentinel_over_tls(
    pki: &Pki,
    primary_address: &str,
) -> Result<ContainerAsync<GenericImage>, BoxError> {
    let image = GenericImage::new("redis", "7.0-alpine").with_exposed_port(SENTINEL_PORT.tcp());
    let _starting = support::container_start::permit().await?;
    let container =
        support::start_awaiting_tls_files(image, "redis-sentinel /tls/sentinel.conf").await?;
    let issued = pki.issue(&certificate_for(&support::names_of(&container).await?)?)?;
    let sentinel_conf = format!(
        "port 0\n\
         tls-port {SENTINEL_PORT}\n\
         tls-cert-file /tls/server.crt\n\
         tls-key-file /tls/server.key\n\
         tls-ca-cert-file /tls/ca.crt\n\
         tls-replication yes\n\
         tls-auth-clients no\n\
         sentinel monitor {MASTER_NAME} {primary_address} 6379 1\n"
    );
    let ca_pem = pki.ca_pem();
    support::install_tls_files(
        &container,
        &[
            ("ca.crt", &ca_pem),
            ("server.crt", &issued.cert_pem),
            ("server.key", &issued.key_pem),
            ("sentinel.conf", &sentinel_conf),
        ],
        "+monitor master",
    )
    .await?;
    Ok(container)
}

#[tokio::test]
async fn a_node_finds_the_primary_through_sentinels_over_tls() {
    let pki = Pki::new().unwrap();
    let mut primary_names = Vec::new();
    let _primary = Server::Redis
        .start_tls(
            &pki,
            |names| {
                primary_names = names.to_vec();
                trusted(&pki)(names)
            },
            None,
        )
        .await
        .unwrap();
    let primary_address = primary_names.last().unwrap();
    let sentinel = start_sentinel_over_tls(&pki, primary_address)
        .await
        .unwrap();
    let (sentinel_host, sentinel_port) =
        support::published_at(&sentinel, SENTINEL_PORT, support::Speaks::Tls)
            .await
            .unwrap();
    let sentinel_node = format!("{sentinel_host}:{sentinel_port}");
    let config = RedisConfig {
        mode: RedisMode::Sentinel,
        sentinel: Some(SentinelConfig {
            master_name: MASTER_NAME.to_owned(),
            nodes: vec![sentinel_node.parse().unwrap()],
            password: None,
        }),
        ..with_tls(trusting_the_ca())
    };
    let ca_pem = pki.ca_pem();

    connects_migrates_and_passes_the_layout_check(
        settings(&config, "redis://named-by-sentinel", &[(CA_FILE, &ca_pem)]).unwrap(),
    )
    .await
    .unwrap();
}
