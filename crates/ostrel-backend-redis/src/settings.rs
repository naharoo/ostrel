use std::borrow::Cow;
use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::Retention;
use ostrel_config::{
    HostPort, RedisConfig, RedisEndpoint, RedisMode, SecretResolutionError, SecretSource,
    SentinelConfig,
};
use redis::io::tcp::{TcpSettings, socket2::TcpKeepalive};
use redis::sentinel::{SentinelClient, SentinelClientBuilder, SentinelServerType};
use redis::{
    ConnectionAddr, ConnectionInfo, IntoConnectionInfo, ProtocolVersion, RedisConnectionInfo,
    RedisError, RedisResult,
};

use crate::keys::{KeyPrefix, KeyPrefixError};
use crate::tls::{InvalidPem, RedisTls, ServerCheck, Transport};

/// How the adapter reaches Redis and names its keys, with every secret resolved.
#[derive(Debug)]
pub struct RedisSettings {
    pub(crate) target: RedisTarget,
    pub(crate) key_prefix: KeyPrefix,
    pub(crate) pool_size: NonZeroU32,
    /// How many connections the node's subscriptions are spread over.
    pub(crate) pubsub_connections: NonZeroU32,
    pub(crate) command_timeout: Duration,
    /// What the Backend keeps, which `sweep` is not told.
    pub(crate) retention: Retention,
}

/// The Redis primary commands go to: one server, or the primary that Sentinel names.
pub enum RedisTarget {
    Standalone(ConnectionInfo),
    /// The URL's host is not used: the sentinels name the primary. Its credentials and database apply to it.
    /// With TLS, both the sentinels and the primary are reached over it.
    Sentinel {
        master_name: String,
        /// The sentinels as lowercase `host:port`, sorted: which deployment the master is named in.
        nodes: Vec<String>,
        client: SentinelClient,
        transport: Transport,
    },
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum SettingsError {
    #[error("cannot read backend.redis.url")]
    Url(#[source] SecretResolutionError),
    #[error("backend.redis.url is not a Redis URL")]
    InvalidUrl {
        #[source]
        source: RedisError,
    },
    #[error(
        "backend.redis.url must not turn off certificate checks with #insecure; set backend.redis.tls.insecure_skip_verify instead"
    )]
    InsecureUrlFragment,
    #[error("TLS cannot secure the Unix socket that backend.redis.url names")]
    TlsOverUnixSocket,
    #[error("backend.redis.tls settings need backend.redis.tls.enabled")]
    TlsSettingsWithoutTls,
    #[error(
        "backend.redis.tls.ca_file is unused while backend.redis.tls.insecure_skip_verify is set"
    )]
    CaFileWithInsecureSkipVerify,
    #[error("cannot read backend.redis.tls.ca_file")]
    CaFile(#[source] SecretResolutionError),
    #[error("backend.redis.tls.ca_file is not valid PEM")]
    CaFileInvalid(#[source] InvalidPem),
    #[error("backend.redis.tls.ca_file holds no PEM certificate")]
    CaFileWithoutCertificates,
    #[error("backend.redis.tls.ca_file holds a certificate that cannot be trusted as an authority")]
    CaFileUntrustworthy(#[source] rustls::Error),
    #[error("cannot read backend.redis.tls.client_cert.cert_file")]
    ClientCertFile(#[source] SecretResolutionError),
    #[error("backend.redis.tls.client_cert.cert_file is not valid PEM")]
    ClientCertInvalid(#[source] InvalidPem),
    #[error("backend.redis.tls.client_cert.cert_file holds no PEM certificate")]
    ClientCertWithoutCertificates,
    #[error("cannot read backend.redis.tls.client_cert.key")]
    ClientKey(#[source] SecretResolutionError),
    /// Carries no source: the PEM parser's error can quote a line of the key.
    #[error("backend.redis.tls.client_cert.key is not a PEM private key")]
    ClientKeyInvalid,
    #[error("backend.redis.tls.client_cert.key is not the key of the certificate in cert_file")]
    ClientKeyMismatch(#[source] rustls::Error),
    #[error(transparent)]
    KeyPrefix(#[from] KeyPrefixError),
    #[error("backend.redis.pool_size must be at least 1")]
    ZeroPoolSize,
    #[error("backend.redis.pubsub_connections must be at least 1")]
    ZeroPubsubConnections,
    #[error("backend.redis.command_timeout must be positive")]
    ZeroCommandTimeout,
    #[error("backend.redis names no endpoint")]
    NoShards,
    #[error(
        "backend.redis.shards[{second}] names the same server as backend.redis.shards[{first}]"
    )]
    DuplicateShard { first: usize, second: usize },
    /// A fault of a value the shard inherits from the section, so the key it names is the section's.
    #[error("backend.redis.shards[{index}]: {}", causes(.fault))]
    Shard {
        index: usize,
        fault: Box<SettingsError>,
    },
    /// A fault of a value the shard sets, whose message names the key of the shard and carries its causes.
    #[error("{}", in_shard(.fault, *.index))]
    ShardOwn {
        index: usize,
        fault: Box<SettingsError>,
    },
    #[error(
        "backend.redis names {count} endpoints where one server is served; open them as shards"
    )]
    SeveralShards { count: usize },
    #[error("backend.redis.mode sentinel needs backend.redis.sentinel")]
    SentinelSectionMissing,
    #[error("backend.redis.sentinel is set but backend.redis.mode is standalone")]
    SentinelSectionUnused,
    #[error("cannot read backend.redis.sentinel.password")]
    SentinelPassword(#[source] SecretResolutionError),
    #[error("invalid Sentinel settings")]
    Sentinel {
        #[source]
        source: RedisError,
    },
}

/// The message of `error` followed by each of its causes.
fn causes(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        message = format!("{message}: {cause}");
        next = cause.source();
    }
    message
}

/// The message of `fault` with the keys it names placed under shard `index`, then its causes as they are.
fn in_shard(fault: &SettingsError, index: usize) -> String {
    let head = fault
        .to_string()
        .replace("backend.redis.", &format!("backend.redis.shards[{index}]."));
    match std::error::Error::source(fault) {
        Some(cause) => format!("{head}: {}", causes(cause)),
        None => head,
    }
}

impl SettingsError {
    /// Whether the fault is of a value the endpoint sets itself rather than inherits from the section.
    fn is_set_by(&self, endpoint: &RedisEndpoint) -> bool {
        match self {
            Self::Url(_)
            | Self::InvalidUrl { .. }
            | Self::InsecureUrlFragment
            | Self::TlsOverUnixSocket => true,
            Self::ZeroPoolSize => endpoint.pool_size.is_some(),
            Self::SentinelPassword(_) | Self::Sentinel { .. } => endpoint.sentinel.is_some(),
            Self::TlsSettingsWithoutTls
            | Self::CaFileWithInsecureSkipVerify
            | Self::CaFile(_)
            | Self::CaFileInvalid(_)
            | Self::CaFileWithoutCertificates
            | Self::CaFileUntrustworthy(_)
            | Self::ClientCertFile(_)
            | Self::ClientCertInvalid(_)
            | Self::ClientCertWithoutCertificates
            | Self::ClientKey(_)
            | Self::ClientKeyInvalid
            | Self::ClientKeyMismatch(_) => endpoint.tls.is_some(),
            Self::KeyPrefix(_)
            | Self::ZeroPubsubConnections
            | Self::ZeroCommandTimeout
            | Self::NoShards
            | Self::DuplicateShard { .. }
            | Self::Shard { .. }
            | Self::ShardOwn { .. }
            | Self::SeveralShards { .. }
            | Self::SentinelSectionMissing
            | Self::SentinelSectionUnused => false,
        }
    }
}

impl RedisSettings {
    /// Settings with one pub/sub connection; see [`RedisSettings::with_pubsub_connections`].
    pub fn new(
        target: RedisTarget,
        key_prefix: KeyPrefix,
        pool_size: NonZeroU32,
        command_timeout: Duration,
    ) -> Result<Self, SettingsError> {
        if command_timeout.is_zero() {
            return Err(SettingsError::ZeroCommandTimeout);
        }
        Ok(Self {
            target,
            key_prefix,
            pool_size,
            pubsub_connections: NonZeroU32::MIN,
            command_timeout,
            retention: Retention::default(),
        })
    }

    /// Spreads the node's subscriptions over `connections` pub/sub connections.
    #[must_use]
    pub fn with_pubsub_connections(self, connections: NonZeroU32) -> Self {
        Self {
            pubsub_connections: connections,
            ..self
        }
    }

    /// Keeps what `retention` says, where the settings keep what [`Retention::default`] says.
    #[must_use]
    pub fn with_retention(self, retention: Retention) -> Self {
        Self { retention, ..self }
    }

    /// Settings from the `backend.redis` config section of one endpoint, reading its secrets from `secrets`.
    pub fn from_config(
        config: &RedisConfig,
        secrets: &SecretSource<'_>,
    ) -> Result<Self, SettingsError> {
        match config.endpoints.as_slice() {
            [] => Err(SettingsError::NoShards),
            [endpoint] => Self::for_endpoint(config, endpoint, secrets),
            endpoints => Err(SettingsError::SeveralShards {
                count: endpoints.len(),
            }),
        }
    }

    /// The settings of each shard of the `backend.redis` config section, in the order of its endpoints. A shard
    /// connects with its own address, mode, Sentinel, TLS and pool size where it sets them; the key prefix, the
    /// command timeout and the pub/sub connections are the section's on every shard. One endpoint gives what
    /// [`RedisSettings::from_config`] gives.
    pub fn shards_from_config(
        config: &RedisConfig,
        secrets: &SecretSource<'_>,
    ) -> Result<Vec<Self>, SettingsError> {
        let endpoints = config.endpoints.as_slice();
        match endpoints {
            [] => return Err(SettingsError::NoShards),
            [_] => return Self::from_config(config, secrets).map(|settings| vec![settings]),
            _ => {}
        }
        let mut shards: Vec<Self> = Vec::with_capacity(endpoints.len());
        for (index, endpoint) in endpoints.iter().enumerate() {
            let settings = Self::for_endpoint(config, endpoint, secrets).map_err(|source| {
                let source = Box::new(source);
                if source.is_set_by(endpoint) {
                    SettingsError::ShardOwn {
                        index,
                        fault: source,
                    }
                } else {
                    SettingsError::Shard {
                        index,
                        fault: source,
                    }
                }
            })?;
            if let Some(first) = shards
                .iter()
                .position(|earlier| earlier.reaches_keyspace_of(&settings))
            {
                return Err(SettingsError::DuplicateShard {
                    first,
                    second: index,
                });
            }
            shards.push(settings);
        }
        Ok(shards)
    }

    /// Whether the two settings reach one keyspace, which two shards would then share every key of: the same
    /// server host and port and database number, whatever the credentials, the scheme or the spelling of the URL;
    /// for Sentinel, the same master name on sentinels that share a node, since a sentinel belongs to one
    /// deployment and two deployments may each name their master `mymaster`. Two spellings of one host are not
    /// told apart.
    fn reaches_keyspace_of(&self, other: &Self) -> bool {
        match (&self.target, &other.target) {
            (RedisTarget::Standalone(mine), RedisTarget::Standalone(theirs)) => {
                mine.addr()
                    .to_string()
                    .eq_ignore_ascii_case(&theirs.addr().to_string())
                    && mine.redis_settings().db() == theirs.redis_settings().db()
            }
            (
                RedisTarget::Sentinel {
                    master_name: mine,
                    nodes: my_nodes,
                    ..
                },
                RedisTarget::Sentinel {
                    master_name: theirs,
                    nodes: their_nodes,
                    ..
                },
            ) => mine == theirs && my_nodes.iter().any(|node| their_nodes.contains(node)),
            _ => false,
        }
    }

    fn for_endpoint(
        config: &RedisConfig,
        endpoint: &RedisEndpoint,
        secrets: &SecretSource<'_>,
    ) -> Result<Self, SettingsError> {
        let options = config.options_of(endpoint);
        let tls = RedisTls::from_config(options.tls, secrets)?;
        let url = endpoint.url.resolve(secrets).map_err(SettingsError::Url)?;
        let url = String::from_utf8_lossy(url.expose());
        let target = match (options.mode, options.sentinel) {
            (RedisMode::Standalone, None) => RedisTarget::standalone_over(&url, tls.as_ref())?,
            (RedisMode::Sentinel, Some(sentinel)) => {
                sentinel_target(sentinel, &url, secrets, tls.as_ref())?
            }
            (RedisMode::Sentinel, None) => return Err(SettingsError::SentinelSectionMissing),
            (RedisMode::Standalone, Some(_)) => return Err(SettingsError::SentinelSectionUnused),
        };
        let pubsub_connections = NonZeroU32::new(config.pubsub_connections)
            .ok_or(SettingsError::ZeroPubsubConnections)?;
        Ok(Self::new(
            target,
            config.key_prefix.clone(),
            NonZeroU32::new(options.pool_size).ok_or(SettingsError::ZeroPoolSize)?,
            config.command_timeout.into(),
        )?
        .with_pubsub_connections(pubsub_connections))
    }

    /// How the node's connections to Redis travel, for the startup warning [`Transport::warning`] gives.
    pub fn transport(&self) -> Transport {
        self.target.transport()
    }

    /// Where the node connects, as a host and port that shows no credential: the primary's address, or for
    /// Sentinel the master it follows.
    pub fn endpoint(&self) -> String {
        match &self.target {
            RedisTarget::Standalone(info) => info.addr().to_string(),
            RedisTarget::Sentinel { master_name, .. } => format!("sentinel:{master_name}"),
        }
    }
}

impl RedisTarget {
    /// One server, over TLS verified by the system's root certificates when the URL's scheme is `rediss` or
    /// `valkeys`, in plain text otherwise.
    pub fn standalone(url: &str) -> Result<Self, SettingsError> {
        Self::standalone_over(url, None)
    }

    /// One server, over `tls` whatever the URL's scheme.
    pub fn standalone_with_tls(url: &str, tls: &RedisTls) -> Result<Self, SettingsError> {
        Self::standalone_over(url, Some(tls))
    }

    fn standalone_over(url: &str, tls: Option<&RedisTls>) -> Result<Self, SettingsError> {
        let info = parse_url(url)?;
        let secured = match tls_for(&info, tls) {
            Some(tls) => tls.secure(info)?,
            None => info,
        };
        Ok(Self::Standalone(secured))
    }

    /// The primary the sentinels name, over `tls`, or over TLS verified by the system's root certificates
    /// when the URL's scheme asks for it.
    pub fn sentinel(
        master_name: &str,
        sentinels: &[HostPort],
        sentinel_password: Option<&str>,
        primary_url: &str,
        tls: Option<&RedisTls>,
    ) -> Result<Self, SettingsError> {
        let primary = parse_url(primary_url)?;
        let tls = tls_for(&primary, tls);
        let client = sentinel_client(
            master_name,
            sentinels,
            sentinel_password,
            primary.redis_settings(),
            tls.as_deref(),
        )
        .map_err(|source| SettingsError::Sentinel { source })?;
        let mut nodes: Vec<String> = sentinels
            .iter()
            .map(|node| format!("{}:{}", node.host(), node.port()).to_ascii_lowercase())
            .collect();
        nodes.sort();
        nodes.dedup();
        Ok(Self::Sentinel {
            master_name: master_name.to_owned(),
            nodes,
            client,
            transport: tls.map_or(Transport::Plaintext, |tls| tls.transport()),
        })
    }

    pub fn transport(&self) -> Transport {
        match self {
            Self::Standalone(info) => {
                let ConnectionAddr::TcpTls { insecure, .. } = info.addr() else {
                    return Transport::Plaintext;
                };
                Transport::Tls(if *insecure {
                    ServerCheck::Skip
                } else {
                    ServerCheck::Verify
                })
            }
            Self::Sentinel { transport, .. } => *transport,
        }
    }
}

/// The configured TLS, else TLS verified by the system's root certificates when the URL's scheme asks for it.
fn tls_for<'tls>(
    info: &ConnectionInfo,
    configured: Option<&'tls RedisTls>,
) -> Option<Cow<'tls, RedisTls>> {
    match (configured, info.addr()) {
        (Some(tls), _) => Some(Cow::Borrowed(tls)),
        (None, ConnectionAddr::TcpTls { .. }) => Some(Cow::Owned(RedisTls::system_roots())),
        (None, _) => None,
    }
}

/// A peer that vanished without closing its connection (a lost host, a dropped route) is found by the kernel
/// within `KEEPALIVE_IDLE + KEEPALIVE_INTERVAL * KEEPALIVE_PROBES`, and by `TCP_USER_TIMEOUT` where the platform
/// has it, not after the retransmission limit of about fifteen minutes.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_PROBES: u32 = 3;
#[cfg(any(target_os = "android", target_os = "fuchsia", target_os = "linux"))]
const USER_TIMEOUT: Duration = Duration::from_secs(60);

fn tcp_settings() -> TcpSettings {
    let settings = TcpSettings::default().set_keepalive(
        TcpKeepalive::new()
            .with_time(KEEPALIVE_IDLE)
            .with_interval(KEEPALIVE_INTERVAL)
            .with_retries(KEEPALIVE_PROBES),
    );
    #[cfg(any(target_os = "android", target_os = "fuchsia", target_os = "linux"))]
    let settings = settings.set_user_timeout(USER_TIMEOUT);
    settings
}

fn sentinel_client(
    master_name: &str,
    sentinels: &[HostPort],
    sentinel_password: Option<&str>,
    primary: &RedisConnectionInfo,
    tls: Option<&RedisTls>,
) -> RedisResult<SentinelClient> {
    let sentinels = sentinels.iter().map(|sentinel| {
        let (host, port) = (sentinel.host().to_owned(), sentinel.port());
        match tls {
            Some(_) => ConnectionAddr::TcpTls {
                host,
                port,
                insecure: false,
                tls_params: None,
            },
            None => ConnectionAddr::Tcp(host, port),
        }
    });
    let mut builder =
        SentinelClientBuilder::new(sentinels, master_name, SentinelServerType::Master)?
            .set_client_to_redis_db(primary.db())
            .set_client_to_redis_protocol(primary.protocol())
            .set_client_to_redis_tcp_settings(tcp_settings())
            .set_client_to_sentinel_tcp_settings(tcp_settings());
    if let Some(tls) = tls {
        builder = builder
            .set_client_to_sentinel_tls_mode(tls.mode())
            .set_client_to_sentinel_certificates(tls.certificates())
            .set_client_to_redis_tls_mode(tls.mode())
            .set_client_to_redis_certificates(tls.certificates());
    }
    if let Some(username) = primary.username() {
        builder = builder.set_client_to_redis_username(username);
    }
    if let Some(password) = primary.password() {
        builder = builder.set_client_to_redis_password(password);
    }
    if let Some(password) = sentinel_password {
        builder = builder.set_client_to_sentinel_password(password);
    }
    builder.build()
}

fn sentinel_target(
    sentinel: &SentinelConfig,
    primary_url: &str,
    secrets: &SecretSource<'_>,
    tls: Option<&RedisTls>,
) -> Result<RedisTarget, SettingsError> {
    let password = sentinel
        .password
        .as_ref()
        .map(|password| password.resolve(secrets))
        .transpose()
        .map_err(SettingsError::SentinelPassword)?;
    let password = password.map(|password| String::from_utf8_lossy(password.expose()).into_owned());
    RedisTarget::sentinel(
        &sentinel.master_name,
        &sentinel.nodes,
        password.as_deref(),
        primary_url,
        tls,
    )
}

/// Commands go over RESP3, which every supported server speaks.
fn parse_url(url: &str) -> Result<ConnectionInfo, SettingsError> {
    if redis::parse_redis_url(url).is_some_and(|url| url.fragment() == Some("insecure")) {
        return Err(SettingsError::InsecureUrlFragment);
    }
    let info = url
        .into_connection_info()
        .map_err(|source| SettingsError::InvalidUrl { source })?
        .set_tcp_settings(tcp_settings());
    let redis_settings = info
        .redis_settings()
        .clone()
        .set_protocol(ProtocolVersion::RESP3);
    Ok(info.set_redis_settings(redis_settings))
}

impl fmt::Debug for RedisTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standalone(info) => f.debug_tuple("Standalone").field(info).finish(),
            Self::Sentinel {
                master_name,
                transport,
                ..
            } => f
                .debug_struct("Sentinel")
                .field("master_name", master_name)
                .field("transport", transport)
                .finish_non_exhaustive(),
        }
    }
}

#[cfg(test)]
#[path = "settings_test.rs"]
mod settings_test;
