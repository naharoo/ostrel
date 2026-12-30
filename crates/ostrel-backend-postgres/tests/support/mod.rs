//! Postgres servers for the integration tests, started in Docker with testcontainers: plain, serving TLS with
//! certificates made up for the test, with a serving role that holds nothing beyond its own schema, and behind
//! `PgBouncer` in transaction pooling.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use ostrel_backend::BoxError;
use ostrel_backend_postgres::{PostgresSettings, PostgresTls, SchemaName};
use ostrel_config::{BackendTlsConfig, SecretSource};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DistinguishedName, DnType, IsCa, KeyPair,
    KeyUsagePurpose,
};
use testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

/// The oldest supported major version, and the newest stable one.
pub(crate) const OLDEST: &str = "15-alpine";
pub(crate) const NEWEST: &str = "18-alpine";
/// `PgBouncer` 1.21 added the protocol-level prepared statements the adapter relies on being safe behind it.
const PGBOUNCER: (&str, &str) = ("edoburu/pgbouncer", "v1.25.1-p0");

const POSTGRES_PORT: u16 = 5432;
/// Server sessions `PgBouncer` keeps for the node: one, so that every test sees the same session whatever it did
/// before, which is what the tests of session state need. A test of contention asks for more.
const DEFAULT_POOL_SIZE: u32 = 1;
const SUPERUSER_PASSWORD: &str = "ostrel-superuser";
pub(crate) const SERVING_ROLE: &str = "ostrel_serving";
const SERVING_PASSWORD: &str = "ostrel-serving";
const TLS_DIR: &str = "/tls";
const CA_FILE: &str = "/etc/ostrel/postgres-ca.pem";
/// What a container that said it is ready is given to accept a connection through its published port.
const READY_WITHIN: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// The command timeout of the settings the harness gives, far above what any step of a test takes.
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// How the node reaches the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variant {
    Plain,
    Tls,
    /// The node serves as a role that owns its schema and holds no privilege on the database.
    LeastPrivilege,
    /// Through `PgBouncer` in transaction pooling; notifications off.
    PgBouncer,
    /// Through `PgBouncer` for commands, and straight to the server for the listen connections.
    PgBouncerWithDirectListenUrl,
}

/// A server and whatever stands between it and the node, running.
pub(crate) struct Running {
    variant: Variant,
    /// Where an administrator reaches the server, never through a pooler.
    admin_url: String,
    /// Where the node reaches it.
    node_url: String,
    /// The address `PgBouncer` connects to the server from, where the variant has one.
    pooler_address: Option<String>,
    tls: Option<PostgresTls>,
    _containers: Vec<ContainerAsync<GenericImage>>,
}

pub(crate) async fn start(variant: Variant, tag: &str) -> Result<Running, BoxError> {
    start_with_pool_size(variant, tag, DEFAULT_POOL_SIZE).await
}

/// Like `start`, with `pool_size` server sessions for `PgBouncer` where the variant has one.
pub(crate) async fn start_with_pool_size(
    variant: Variant,
    tag: &str,
    pool_size: u32,
) -> Result<Running, BoxError> {
    let mut containers = Vec::new();
    let (server, host, port, tls) = if variant == Variant::Tls {
        let pki = Pki::new()?;
        let container = start_with_tls_files(tag).await?;
        let issued = pki.issue(&certificate_for(&names_of(&container).await?)?)?;
        install_tls_files(&container, &issued, &pki.ca_pem()).await?;
        let host = container.get_host().await?.to_string();
        let port = container.get_host_port_ipv4(POSTGRES_PORT).await?;
        (container, host, port, Some(trusting(&pki)?))
    } else {
        let container = start_plain(tag).await?;
        let host = container.get_host().await?.to_string();
        let port = container.get_host_port_ipv4(POSTGRES_PORT).await?;
        (container, host, port, None)
    };
    let admin_url = format!("postgres://postgres:{SUPERUSER_PASSWORD}@{host}:{port}/postgres");
    let mut node_url = match variant {
        Variant::LeastPrivilege => {
            format!("postgres://{SERVING_ROLE}:{SERVING_PASSWORD}@{host}:{port}/postgres")
        }
        Variant::Plain
        | Variant::Tls
        | Variant::PgBouncer
        | Variant::PgBouncerWithDirectListenUrl => admin_url.clone(),
    };
    until_it_accepts(&admin_url, tls.as_ref()).await?;
    if variant == Variant::LeastPrivilege {
        administer(
            &admin_url,
            &format!("CREATE ROLE {SERVING_ROLE} LOGIN PASSWORD '{SERVING_PASSWORD}'"),
        )
        .await?;
        administer(
            &admin_url,
            "REVOKE TEMPORARY ON DATABASE postgres FROM PUBLIC",
        )
        .await?;
    }
    let mut pooler_address = None;
    if matches!(
        variant,
        Variant::PgBouncer | Variant::PgBouncerWithDirectListenUrl
    ) {
        let bridge = server.get_bridge_ip_address().await?;
        let bouncer = start_pgbouncer(&bridge.to_string(), pool_size).await?;
        let bouncer_host = bouncer.get_host().await?.to_string();
        let bouncer_port = bouncer.get_host_port_ipv4(POSTGRES_PORT).await?;
        node_url = format!(
            "postgres://postgres:{SUPERUSER_PASSWORD}@{bouncer_host}:{bouncer_port}/postgres"
        );
        until_it_accepts(&node_url, None).await?;
        pooler_address = Some(bouncer.get_bridge_ip_address().await?.to_string());
        containers.push(bouncer);
    }
    containers.push(server);
    Ok(Running {
        variant,
        admin_url,
        node_url,
        pooler_address,
        tls,
        _containers: containers,
    })
}

impl Running {
    /// Prepares the schema `name` for one test: the least-privilege role owns the one its administrator made,
    /// and every other node makes its own with `migrate`.
    /// Where an administrator reaches the server, never through a pooler.
    pub(crate) fn admin_url(&self) -> &str {
        &self.admin_url
    }

    /// The address the pooler connects to the server from.
    pub(crate) fn pooler_address(&self) -> Option<&str> {
        self.pooler_address.as_deref()
    }

    /// Where the node reaches the server: through the pooler, where the variant has one.
    pub(crate) fn node_url(&self) -> &str {
        &self.node_url
    }

    /// The `host:port` the node's URL names.
    pub(crate) fn node_address(&self) -> Result<&str, BoxError> {
        let (_credentials, rest) = self
            .node_url
            .rsplit_once('@')
            .ok_or("the node URL names no host")?;
        Ok(rest
            .split_once('/')
            .map_or(rest, |(address, _database)| address))
    }

    /// The node's URL with its `host:port` replaced by `address`.
    pub(crate) fn node_url_through(&self, address: &str) -> Result<String, BoxError> {
        Ok(self.node_url.replacen(self.node_address()?, address, 1))
    }

    pub(crate) async fn prepare_schema(&self, name: &str) -> Result<(), BoxError> {
        if self.variant == Variant::LeastPrivilege {
            administer(
                &self.admin_url,
                &format!("CREATE SCHEMA {name} AUTHORIZATION {SERVING_ROLE}"),
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) fn settings(&self, schema: &str) -> Result<PostgresSettings, BoxError> {
        self.settings_trusting(schema, self.tls.as_ref())
    }

    /// Settings as `settings` gives them, with the command timeout `timeout`.
    pub(crate) fn settings_within(
        &self,
        schema: &str,
        timeout: Duration,
    ) -> Result<PostgresSettings, BoxError> {
        self.settings_for(schema, self.tls.as_ref(), timeout)
    }

    /// Settings that reach the server as the variant does, but over `tls` where the variant has its own.
    pub(crate) fn settings_trusting(
        &self,
        schema: &str,
        tls: Option<&PostgresTls>,
    ) -> Result<PostgresSettings, BoxError> {
        self.settings_for(schema, tls, COMMAND_TIMEOUT)
    }

    fn settings_for(
        &self,
        schema: &str,
        tls: Option<&PostgresTls>,
        timeout: Duration,
    ) -> Result<PostgresSettings, BoxError> {
        let settings = PostgresSettings::new(
            &self.node_url,
            tls,
            SchemaName::new(schema)?,
            NonZeroU32::new(4).ok_or("a pool needs a connection")?,
            timeout,
        )?;
        Ok(match self.variant {
            Variant::PgBouncer => settings.without_notifications(),
            Variant::PgBouncerWithDirectListenUrl => {
                settings.with_listen_url(&self.admin_url, self.tls.as_ref())?
            }
            Variant::Plain | Variant::Tls | Variant::LeastPrivilege => settings,
        })
    }
}

async fn start_plain(tag: &str) -> Result<ContainerAsync<GenericImage>, BoxError> {
    Ok(postgres_image(tag)
        .with_wait_for(WaitFor::message_on_stderr(
            "database system is ready to accept connections",
        ))
        .with_env_var("POSTGRES_PASSWORD", SUPERUSER_PASSWORD)
        .with_container_name(unique_name("postgres"))
        .start()
        .await?)
}

/// A server that starts once the TLS files are installed, as their certificate can only be issued once the
/// container's addresses are known.
async fn start_with_tls_files(tag: &str) -> Result<ContainerAsync<GenericImage>, BoxError> {
    let launch = format!(
        "until [ -f {TLS_DIR}/ready ]; do sleep 0.1; done; exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file={TLS_DIR}/server.crt -c ssl_key_file={TLS_DIR}/server.key"
    );
    Ok(postgres_image(tag)
        .with_entrypoint("sh")
        .with_cmd(["-c", launch.as_str()])
        .with_env_var("POSTGRES_PASSWORD", SUPERUSER_PASSWORD)
        .with_container_name(unique_name("postgres-tls"))
        .start()
        .await?)
}

fn postgres_image(tag: &str) -> GenericImage {
    GenericImage::new("postgres", tag).with_exposed_port(POSTGRES_PORT.tcp())
}

async fn install_tls_files(
    container: &ContainerAsync<GenericImage>,
    issued: &Issued,
    ca_pem: &str,
) -> Result<(), BoxError> {
    let mut script = format!("mkdir -p {TLS_DIR}");
    for (name, contents) in [
        ("ca.crt", ca_pem),
        ("server.crt", issued.cert_pem.as_str()),
        ("server.key", issued.key_pem.as_str()),
    ] {
        if contents.contains('\'') {
            return Err(format!("{name} must not contain a single quote").into());
        }
        write!(script, " && printf '%s' '{contents}' > {TLS_DIR}/{name}")?;
    }
    write!(
        script,
        " && chown postgres:postgres {TLS_DIR}/* && chmod 600 {TLS_DIR}/server.key && touch {TLS_DIR}/ready"
    )?;
    container
        .exec(
            ExecCommand::new(["sh", "-c", script.as_str()]).with_container_ready_conditions(vec![
                WaitFor::message_on_stderr("database system is ready to accept connections"),
            ]),
        )
        .await?;
    Ok(())
}

async fn start_pgbouncer(
    server_address: &str,
    pool_size: u32,
) -> Result<ContainerAsync<GenericImage>, BoxError> {
    Ok(GenericImage::new(PGBOUNCER.0, PGBOUNCER.1)
        .with_exposed_port(POSTGRES_PORT.tcp())
        .with_wait_for(WaitFor::message_on_stderr("process up"))
        .with_env_var(
            "DATABASE_URL",
            format!("postgres://postgres:{SUPERUSER_PASSWORD}@{server_address}:{POSTGRES_PORT}"),
        )
        .with_env_var("AUTH_TYPE", "scram-sha-256")
        .with_env_var("POOL_MODE", "transaction")
        .with_env_var("MAX_PREPARED_STATEMENTS", "200")
        .with_env_var("MAX_CLIENT_CONN", "400")
        .with_env_var("DEFAULT_POOL_SIZE", pool_size.to_string())
        .with_container_name(unique_name("pgbouncer"))
        .start()
        .await?)
}

fn unique_name(role: &str) -> String {
    format!(
        "ostrel-postgres-tests-{role}-{}",
        uuid::Uuid::now_v7().simple()
    )
}

/// Runs `sql` as the superuser, straight at the server.
pub(crate) async fn administer(url: &str, sql: &str) -> Result<(), BoxError> {
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await?;
    let driver = tokio::spawn(connection);
    let ran = client.batch_execute(sql).await;
    drop(client);
    drop(driver.await);
    Ok(ran?)
}

/// The first column of the first row `sql` answers, as text, asked straight at the server as the superuser.
pub(crate) async fn ask(url: &str, sql: &str) -> Result<String, BoxError> {
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await?;
    let driver = tokio::spawn(connection);
    let answered = client.simple_query(sql).await;
    drop(client);
    drop(driver.await);
    first_column(&answered?)
}

/// The first column of the first row of the answer of a simple query, as text.
pub(crate) fn first_column(
    answered: &[tokio_postgres::SimpleQueryMessage],
) -> Result<String, BoxError> {
    for message in answered {
        if let tokio_postgres::SimpleQueryMessage::Row(row) = message {
            return Ok(row.get(0).ok_or("the answer is null")?.to_owned());
        }
    }
    Err("the query returned no row".into())
}

/// A service that said it is ready is taken as accepting once a connection to it is answered, which is not
/// what its ready line proves: the image's init server logs the same line, and a forwarder opens the published
/// port before the service behind it answers.
async fn until_it_accepts(url: &str, tls: Option<&PostgresTls>) -> Result<(), BoxError> {
    let mut last = String::from("no attempt finished");
    let looking = async {
        loop {
            match attempt(url, tls).await {
                Ok(()) => return,
                Err(error) => last = error.to_string(),
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    };
    tokio::time::timeout(READY_WITHIN, looking)
        .await
        .map_err(|_elapsed| {
            format!("Postgres did not accept a connection within {READY_WITHIN:?}: {last}").into()
        })
}

async fn attempt(url: &str, tls: Option<&PostgresTls>) -> Result<(), BoxError> {
    // The readiness probe speaks plaintext, which a TLS server also accepts, and checks no certificate.
    let _ = tls;
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await?;
    let driver = tokio::spawn(connection);
    let answered = client.simple_query("SELECT 1").await;
    drop(client);
    drop(driver.await);
    answered?;
    Ok(())
}

/// The names a container is reached by: the host tests connect to and its address on the Docker bridge.
async fn names_of(container: &ContainerAsync<GenericImage>) -> Result<Vec<String>, BoxError> {
    let host = container.get_host().await?.to_string();
    let bridge = container.get_bridge_ip_address().await?.to_string();
    Ok(if host == bridge {
        vec![host]
    } else {
        vec![host, bridge]
    })
}

/// TLS that trusts only `ca`, read through the adapter's own configuration path.
pub(crate) fn trusting(ca: &Pki) -> Result<PostgresTls, BoxError> {
    let ca_pem = ca.ca_pem().into_bytes();
    let read_file = move |_: &Path| -> io::Result<Vec<u8>> { Ok(ca_pem.clone()) };
    let env_var = |_: &str| -> Option<OsString> { None };
    let config = BackendTlsConfig {
        enabled: true,
        ca_file: Some(CA_FILE.into()),
        ..BackendTlsConfig::default()
    };
    let tls = PostgresTls::from_config(
        &config,
        &SecretSource {
            env_var: &env_var,
            read_file: &read_file,
        },
    )?;
    Ok(tls.ok_or("TLS is enabled")?)
}

/// A certificate authority made up for one test.
pub(crate) struct Pki {
    ca: CertifiedIssuer<'static, KeyPair>,
}

/// A certificate and its private key, both PEM.
pub(crate) struct Issued {
    pub(crate) cert_pem: String,
    pub(crate) key_pem: String,
}

impl Pki {
    pub(crate) fn new() -> Result<Self, BoxError> {
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params.distinguished_name =
            common_name(&format!("Ostrel test CA {}", uuid::Uuid::now_v7()));
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        Ok(Self {
            ca: CertifiedIssuer::self_signed(params, KeyPair::generate()?)?,
        })
    }

    pub(crate) fn ca_pem(&self) -> String {
        self.ca.pem()
    }

    pub(crate) fn issue(&self, params: &CertificateParams) -> Result<Issued, BoxError> {
        let key = KeyPair::generate()?;
        let cert = params.signed_by(&key, &self.ca)?;
        Ok(Issued {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
        })
    }
}

/// A certificate valid now for `names`, host names or IP addresses, its subject named after the first.
pub(crate) fn certificate_for(names: &[String]) -> Result<CertificateParams, BoxError> {
    let mut params = CertificateParams::new(names.to_vec())?;
    params.distinguished_name = common_name(names.first().map_or("ostrel test", String::as_str));
    Ok(params)
}

fn common_name(name: &str) -> DistinguishedName {
    let mut distinguished_name = DistinguishedName::new();
    distinguished_name.push(DnType::CommonName, name);
    distinguished_name
}
