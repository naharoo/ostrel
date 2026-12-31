//! Redis and Valkey servers for the integration tests, started in Docker with testcontainers, in plain text or
//! serving TLS with certificates made up for the test.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use ostrel_backend::BoxError;
use ostrel_backend_redis::{KeyPrefix, RedisSettings, RedisTarget, RedisTls};
use ostrel_config::{BackendTlsConfig, SecretSource};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DistinguishedName, DnType, IsCa, KeyPair,
    KeyUsagePurpose,
};
use testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

#[path = "../../src/container_name.rs"]
mod container_name;
#[path = "../../src/container_start.rs"]
pub(crate) mod container_start;
#[path = "../../src/published_port.rs"]
mod published_port;

pub(crate) use published_port::Speaks;
use published_port::{Bounds, until_answers};

const PORT: u16 = 6379;
const READY: &str = "Ready to accept connections";
/// Where a TLS server finds its certificates. The server waits for them, as they can only be issued once the
/// container's addresses are known.
const TLS_DIR: &str = "/tls";

/// The servers the adapter supports, each at the oldest supported version.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Server {
    Redis,
    Valkey,
}

impl Server {
    fn base_image(self) -> GenericImage {
        let (name, tag) = match self {
            Self::Redis => ("redis", "7.0-alpine"),
            Self::Valkey => ("valkey/valkey", "7.2-alpine"),
        };
        GenericImage::new(name, tag).with_exposed_port(PORT.tcp())
    }

    fn server_binary(self) -> &'static str {
        match self {
            Self::Redis => "redis-server",
            Self::Valkey => "valkey-server",
        }
    }

    /// Starts the server in a container that is removed when the returned value is dropped.
    pub(crate) async fn start(self) -> Result<RunningServer, BoxError> {
        let mut started = self.start_many(1).await?;
        started.pop().ok_or_else(|| "no server was started".into())
    }

    /// `count` servers, started one after the other in the one slot a test takes for all of them: a slot taken per
    /// container would put every test of a run back in the queue between its containers, behind the tests that
    /// have not started one yet.
    pub(crate) async fn start_many(self, count: u16) -> Result<Vec<RunningServer>, BoxError> {
        container_start::started_in_one_slot(
            &std::env::temp_dir(),
            container_start::SLOTS,
            container_start::QUEUE,
            count,
            || self.start_with_slot(),
        )
        .await
    }

    async fn start_with_slot(self) -> Result<RunningServer, BoxError> {
        let container = self
            .base_image()
            .with_wait_for(WaitFor::message_on_stdout(READY))
            .with_container_name(container_name::unique(self.server_binary()))
            .start()
            .await
            .map_err(|error| docker_needed(&error))?;
        let (host, port) = published_at(&container, PORT, Speaks::Plain).await?;
        Ok(RunningServer {
            url: format!("redis://{host}:{port}"),
            tls: None,
            _container: container,
        })
    }

    /// Starts the server serving TLS only, presenting what `certificate` issues for the names a test reaches
    /// the container by. With `client_ca`, it admits only clients presenting a certificate that authority
    /// signed. The returned server's settings trust `ca`.
    pub(crate) async fn start_tls(
        self,
        ca: &Pki,
        certificate: impl FnOnce(&[String]) -> Result<Issued, BoxError>,
        client_ca: Option<&Pki>,
    ) -> Result<RunningServer, BoxError> {
        let _starting = container_start::permit().await?;
        let auth_clients = if client_ca.is_some() { "yes" } else { "no" };
        let launch = format!(
            "docker-entrypoint.sh {binary} --port 0 --tls-port {PORT} \
             --tls-cert-file {TLS_DIR}/server.crt --tls-key-file {TLS_DIR}/server.key \
             --tls-ca-cert-file {TLS_DIR}/ca.crt --tls-auth-clients {auth_clients}",
            binary = self.server_binary(),
        );
        let container = start_awaiting_tls_files(self.base_image(), &launch).await?;
        let issued = certificate(&names_of(&container).await?)?;
        let client_authority_pem = client_ca.unwrap_or(ca).ca_pem();
        install_tls_files(
            &container,
            &[
                ("ca.crt", &client_authority_pem),
                ("server.crt", &issued.cert_pem),
                ("server.key", &issued.key_pem),
            ],
            READY,
        )
        .await?;
        let (host, port) = published_at(&container, PORT, Speaks::Tls).await?;
        Ok(RunningServer {
            url: format!("rediss://{host}:{port}"),
            tls: Some(trusting(ca)?),
            _container: container,
        })
    }
}

/// The host and the published port of `container`'s `port`, given once the service behind it has answered there:
/// the ready line says the service listens inside the container, and the host reaches it through a forwarder
/// that can open the port later. A failure drops `container`, which removes it.
pub(crate) async fn published_at(
    container: &ContainerAsync<GenericImage>,
    port: u16,
    speaks: Speaks,
) -> Result<(String, u16), BoxError> {
    let host = container.get_host().await?.to_string();
    let published = container.get_host_port_ipv4(port).await?;
    until_answers(
        container.id(),
        &format!("{host}:{published}"),
        speaks,
        Bounds::READY,
    )
    .await?;
    Ok((host, published))
}

fn docker_needed(error: &testcontainers::TestcontainersError) -> BoxError {
    format!("Redis tests need Docker: start the Docker daemon or mount its socket ({error})").into()
}

/// Starts `image` with a shell that runs `launch` once the TLS files are installed.
pub(crate) async fn start_awaiting_tls_files(
    image: GenericImage,
    launch: &str,
) -> Result<ContainerAsync<GenericImage>, BoxError> {
    let script = format!("until [ -f {TLS_DIR}/ready ]; do sleep 0.1; done; exec {launch}");
    image
        .with_entrypoint("sh")
        .with_cmd(["-c", script.as_str()])
        .with_container_name(container_name::unique("tls"))
        .start()
        .await
        .map_err(|error| docker_needed(&error))
}

/// Writes `files` (name and text without single quotes) into the TLS directory, lets the server start and
/// waits for it to log `ready`.
pub(crate) async fn install_tls_files(
    container: &ContainerAsync<GenericImage>,
    files: &[(&str, &str)],
    ready: &str,
) -> Result<(), BoxError> {
    let mut script = format!("mkdir -p {TLS_DIR}");
    for (name, contents) in files {
        if contents.contains('\'') {
            return Err(format!("{name} must not contain a single quote").into());
        }
        write!(script, " && printf '%s' '{contents}' > {TLS_DIR}/{name}")?;
    }
    write!(script, " && touch {TLS_DIR}/ready")?;
    container
        .exec(
            ExecCommand::new(["sh", "-c", script.as_str()])
                .with_container_ready_conditions(vec![WaitFor::message_on_stdout(ready)]),
        )
        .await?;
    Ok(())
}

/// The names a container is reached by: the host tests connect to and its address on the Docker bridge,
/// which is what Sentinel reports for a primary.
pub(crate) async fn names_of(
    container: &ContainerAsync<GenericImage>,
) -> Result<Vec<String>, BoxError> {
    let host = container.get_host().await?.to_string();
    let bridge = container.get_bridge_ip_address().await?.to_string();
    Ok(if host == bridge {
        vec![host]
    } else {
        vec![host, bridge]
    })
}

/// TLS that trusts only `ca`, read through the adapter's own configuration path.
pub(crate) fn trusting(ca: &Pki) -> Result<RedisTls, BoxError> {
    let ca_pem = ca.ca_pem().into_bytes();
    let read_file = move |_: &Path| -> io::Result<Vec<u8>> { Ok(ca_pem.clone()) };
    let env_var = |_: &str| -> Option<OsString> { None };
    let config = BackendTlsConfig {
        enabled: true,
        ca_file: Some("/etc/ostrel/redis-ca.pem".into()),
        ..BackendTlsConfig::default()
    };
    let tls = RedisTls::from_config(
        &config,
        &SecretSource {
            env_var: &env_var,
            read_file: &read_file,
        },
    )?;
    Ok(tls.ok_or("TLS is enabled")?)
}

pub(crate) struct RunningServer {
    pub(crate) url: String,
    tls: Option<RedisTls>,
    _container: ContainerAsync<GenericImage>,
}

impl RunningServer {
    pub(crate) fn settings(&self, key_prefix: &str) -> Result<RedisSettings, BoxError> {
        let pool_size = NonZeroU32::new(4).ok_or("a pool needs a connection")?;
        let target = match &self.tls {
            Some(tls) => RedisTarget::standalone_with_tls(&self.url, tls)?,
            None => RedisTarget::standalone(&self.url)?,
        };
        Ok(RedisSettings::new(
            target,
            KeyPrefix::new(key_prefix)?,
            pool_size,
            Duration::from_secs(600),
        )?)
    }
}

/// A certificate authority made up for one test. Each has a name of its own, so a certificate it issues never
/// names another authority as its issuer.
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
