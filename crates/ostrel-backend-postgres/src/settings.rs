use std::fmt;
use std::num::NonZeroU32;
use std::str::FromStr;
use std::time::Duration;

use ostrel_backend::types::Retention;
use ostrel_config::{
    ClusterConfig, MAX_POSTGRES_LISTEN_CONNECTIONS, PostgresConfig, SecretRef,
    SecretResolutionError, SecretSource,
};
use tokio_postgres::config::{Host, SslMode};

use crate::schema::{SchemaName, SchemaNameError};
use crate::tls::{InvalidPem, PostgresTls, ServerCheck, Transport};

/// How the adapter reaches Postgres and names its objects, with every secret resolved.
#[derive(Debug)]
pub struct PostgresSettings {
    pub(crate) target: Target,
    pub(crate) schema: SchemaName,
    pub(crate) pool_size: NonZeroU32,
    pub(crate) command_timeout: Duration,
    pub(crate) notifications: NotificationSettings,
    /// What the Backend keeps, which `sweep` is not told.
    pub(crate) retention: Retention,
}

/// A server the adapter opens connections to, and how those connections travel.
#[derive(Clone)]
pub(crate) struct Target {
    pub(crate) config: tokio_postgres::Config,
    pub(crate) tls: Option<PostgresTls>,
}

#[derive(Debug)]
pub(crate) struct NotificationSettings {
    pub(crate) enabled: bool,
    /// How many connections `LISTEN`.
    pub(crate) connections: NonZeroU32,
    /// Where the listen connections go when that is not where commands go.
    pub(crate) listen: Option<Target>,
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum SettingsError {
    #[error("backend.postgres is not set")]
    SectionMissing,
    #[error("cannot read backend.postgres.url")]
    Url(#[source] SecretResolutionError),
    #[error("cannot read backend.postgres.notifications.url")]
    ListenUrl(#[source] SecretResolutionError),
    #[error("backend.postgres.url must be a postgres:// or postgresql:// URL")]
    UnsupportedUrlScheme,
    #[error("backend.postgres.notifications.url must be a postgres:// or postgresql:// URL")]
    ListenUnsupportedUrlScheme,
    #[error("backend.postgres.url is not a Postgres URL: {reason}")]
    InvalidUrl { reason: String },
    #[error("backend.postgres.notifications.url is not a Postgres URL: {reason}")]
    ListenInvalidUrl { reason: String },
    #[error(
        "backend.postgres.url asks for sslmode={mode}, which can fall back to plaintext; use disable, require, verify-ca or verify-full, or set backend.postgres.tls.enabled"
    )]
    SslModeRefused { mode: String },
    #[error(
        "backend.postgres.notifications.url asks for sslmode={mode}, which can fall back to plaintext; use disable, require, verify-ca or verify-full, or set backend.postgres.tls.enabled"
    )]
    ListenSslModeRefused { mode: String },
    #[error(
        "backend.postgres.url asks for sslmode=disable while backend.postgres.tls.enabled is set"
    )]
    SslModeDisablesTls,
    #[error(
        "backend.postgres.notifications.url asks for sslmode=disable while backend.postgres.tls.enabled is set"
    )]
    ListenSslModeDisablesTls,
    #[error(
        "backend.postgres.url asks for sslmode={mode}, which verifies the server certificate, while backend.postgres.tls.insecure_skip_verify is set"
    )]
    SslModeContradictsSkipVerify { mode: String },
    #[error(
        "backend.postgres.notifications.url asks for sslmode={mode}, which verifies the server certificate, while backend.postgres.tls.insecure_skip_verify is set"
    )]
    ListenSslModeContradictsSkipVerify { mode: String },
    #[error("TLS cannot secure the Unix socket that backend.postgres.url names")]
    TlsOverUnixSocket,
    #[error("TLS cannot secure the Unix socket that backend.postgres.notifications.url names")]
    ListenTlsOverUnixSocket,
    #[error("backend.postgres.tls settings need backend.postgres.tls.enabled")]
    TlsSettingsWithoutTls,
    #[error(
        "backend.postgres.tls.ca_file is unused while backend.postgres.tls.insecure_skip_verify is set"
    )]
    CaFileWithInsecureSkipVerify,
    #[error("cannot read backend.postgres.tls.ca_file")]
    CaFile(#[source] SecretResolutionError),
    #[error("backend.postgres.tls.ca_file is not valid PEM")]
    CaFileInvalid(#[source] InvalidPem),
    #[error("backend.postgres.tls.ca_file holds no PEM certificate")]
    CaFileWithoutCertificates,
    #[error(
        "backend.postgres.tls.ca_file holds a certificate that cannot be trusted as an authority"
    )]
    CaFileUntrustworthy(#[source] rustls::Error),
    #[error("cannot read backend.postgres.tls.client_cert.cert_file")]
    ClientCertFile(#[source] SecretResolutionError),
    #[error("backend.postgres.tls.client_cert.cert_file is not valid PEM")]
    ClientCertInvalid(#[source] InvalidPem),
    #[error("backend.postgres.tls.client_cert.cert_file holds no PEM certificate")]
    ClientCertWithoutCertificates,
    #[error("cannot read backend.postgres.tls.client_cert.key")]
    ClientKey(#[source] SecretResolutionError),
    /// Carries no source: the PEM parser's error can quote a line of the key.
    #[error("backend.postgres.tls.client_cert.key is not a PEM private key")]
    ClientKeyInvalid,
    #[error("backend.postgres.tls.client_cert.key is not the key of the certificate in cert_file")]
    ClientKeyMismatch(#[source] rustls::Error),
    #[error(transparent)]
    Schema(#[from] SchemaNameError),
    #[error("backend.postgres.pool_size must be at least 1")]
    ZeroPoolSize,
    #[error("backend.postgres.command_timeout must be positive")]
    ZeroCommandTimeout,
    #[error("backend.postgres.notifications.connections must be at least 1")]
    ZeroListenConnections,
    #[error(
        "backend.postgres.notifications.connections must be at most {most}, the number of Postgres channels a deployment listens on"
    )]
    TooManyListenConnections { most: u32 },
}

/// A number of listen connections: one or more, and no more than there are Postgres channels to share among them,
/// since a connection past the last channel would listen on nothing and still be tested and reported lost.
fn listen_connections(count: u32) -> Result<NonZeroU32, SettingsError> {
    if count > MAX_POSTGRES_LISTEN_CONNECTIONS {
        return Err(SettingsError::TooManyListenConnections {
            most: MAX_POSTGRES_LISTEN_CONNECTIONS,
        });
    }
    NonZeroU32::new(count).ok_or(SettingsError::ZeroListenConnections)
}

impl PostgresSettings {
    /// Settings that listen on one connection to the server commands go to; see
    /// [`PostgresSettings::without_notifications`] and [`PostgresSettings::with_listen_url`].
    ///
    /// # Errors
    ///
    /// When the URL is not one the adapter accepts, or the command timeout is zero.
    pub fn new(
        url: &str,
        tls: Option<&PostgresTls>,
        schema: SchemaName,
        pool_size: NonZeroU32,
        command_timeout: Duration,
    ) -> Result<Self, SettingsError> {
        if command_timeout.is_zero() {
            return Err(SettingsError::ZeroCommandTimeout);
        }
        Ok(Self {
            target: Target::parse(url, tls, command_timeout, UrlKey::Main)?,
            schema,
            pool_size,
            command_timeout,
            notifications: NotificationSettings {
                enabled: true,
                connections: NonZeroU32::MIN,
                listen: None,
            },
            retention: Retention::default(),
        })
    }

    /// Settings that report no notifications and open no listen connection.
    #[must_use]
    pub fn without_notifications(mut self) -> Self {
        self.notifications.enabled = false;
        self.notifications.listen = None;
        self
    }

    /// Settings whose listen connections are `connections` many.
    ///
    /// # Errors
    ///
    /// When there are more than the Postgres channels a deployment listens on.
    pub fn with_listen_connections(
        mut self,
        connections: NonZeroU32,
    ) -> Result<Self, SettingsError> {
        self.notifications.connections = listen_connections(connections.get())?;
        Ok(self)
    }

    /// Settings whose listen connections go to `url` instead of the server commands go to.
    ///
    /// # Errors
    ///
    /// When the URL is not one the adapter accepts.
    pub fn with_listen_url(
        mut self,
        url: &str,
        tls: Option<&PostgresTls>,
    ) -> Result<Self, SettingsError> {
        self.notifications.listen = Some(Target::parse(
            url,
            tls,
            self.command_timeout,
            UrlKey::Listen,
        )?);
        Ok(self)
    }

    /// Keeps what `retention` says, where the settings keep what [`Retention::default`] says.
    #[must_use]
    pub fn with_retention(self, retention: Retention) -> Self {
        Self { retention, ..self }
    }

    /// Settings from the `backend.postgres` config section, reading its secrets from `secrets`.
    ///
    /// # Errors
    ///
    /// When the section is missing or a setting is refused.
    pub fn from_config(
        config: &ClusterConfig,
        secrets: &SecretSource<'_>,
    ) -> Result<Self, SettingsError> {
        let postgres = config
            .backend
            .postgres
            .as_ref()
            .ok_or(SettingsError::SectionMissing)?;
        Self::from_section(postgres, secrets)
    }

    /// Settings from a `backend.postgres` section, reading its secrets from `secrets`.
    ///
    /// # Errors
    ///
    /// When a setting is refused.
    pub fn from_section(
        postgres: &PostgresConfig,
        secrets: &SecretSource<'_>,
    ) -> Result<Self, SettingsError> {
        let tls = PostgresTls::from_config(&postgres.tls, secrets)?;
        let command_timeout: Duration = postgres.command_timeout.into();
        if command_timeout.is_zero() {
            return Err(SettingsError::ZeroCommandTimeout);
        }
        let url = resolved(&postgres.url, secrets).map_err(SettingsError::Url)?;
        let target = Target::parse(&url, tls.as_ref(), command_timeout, UrlKey::Main)?;
        let listen = postgres
            .notifications
            .url
            .as_ref()
            .map(|url| {
                let url = resolved(url, secrets).map_err(SettingsError::ListenUrl)?;
                Target::parse(&url, tls.as_ref(), command_timeout, UrlKey::Listen)
            })
            .transpose()?;
        Ok(Self {
            target,
            schema: SchemaName::new(&postgres.schema)?,
            pool_size: NonZeroU32::new(postgres.pool_size).ok_or(SettingsError::ZeroPoolSize)?,
            command_timeout,
            notifications: NotificationSettings {
                enabled: postgres.notifications.enabled,
                connections: listen_connections(postgres.notifications.connections())?,
                listen,
            },
            retention: Retention::default(),
        })
    }

    pub fn schema(&self) -> &SchemaName {
        &self.schema
    }

    /// What a node logs at startup about how its connections to Postgres travel, if it is worth a warning: that
    /// of the commands first, then that of the listen connections, which have a target of their own when
    /// `notifications.url` is set and open only while notifications are on.
    pub fn warning(&self) -> Option<&'static str> {
        transport_of(&self.target).warning().or_else(|| {
            let listen = self.notifications.listen.as_ref()?;
            self.notifications
                .enabled
                .then(|| transport_of(listen).listen_warning())
                .flatten()
        })
    }

    /// What `ostrel migrate` logs about how its connections travel: that of the commands alone, since a
    /// migration opens no listen connection whatever the settings say about notifications.
    pub fn migration_warning(&self) -> Option<&'static str> {
        transport_of(&self.target).warning()
    }
}

fn transport_of(target: &Target) -> Transport {
    target
        .tls
        .as_ref()
        .map_or(Transport::Plaintext, PostgresTls::transport)
}

fn resolved(url: &SecretRef, secrets: &SecretSource<'_>) -> Result<String, SecretResolutionError> {
    let url = url.resolve(secrets)?;
    Ok(String::from_utf8_lossy(url.expose()).into_owned())
}

#[derive(Clone, Copy)]
enum UrlKey {
    Main,
    Listen,
}

/// What a URL's `sslmode` asks for.
enum Asked {
    Unset,
    Plain,
    Tls,
    /// A mode that also promises the server certificate is verified, which `insecure_skip_verify` contradicts.
    Verifies(String),
    /// A mode that may fall back to plaintext, or is none at all.
    Refused(String),
}

impl Asked {
    fn of(mode: Option<&str>) -> Self {
        match mode {
            None => Self::Unset,
            Some("disable") => Self::Plain,
            Some("require") => Self::Tls,
            Some(verifying @ ("verify-ca" | "verify-full")) => Self::Verifies(verifying.to_owned()),
            Some(other) => Self::Refused(other.to_owned()),
        }
    }
}

enum TargetError {
    Scheme,
    Invalid(String),
    SslMode(String),
    DisablesTls,
    ContradictsSkipVerify(String),
    UnixSocket,
}

impl TargetError {
    fn at(self, key: UrlKey) -> SettingsError {
        match (self, key) {
            (Self::Scheme, UrlKey::Main) => SettingsError::UnsupportedUrlScheme,
            (Self::Scheme, UrlKey::Listen) => SettingsError::ListenUnsupportedUrlScheme,
            (Self::Invalid(reason), UrlKey::Main) => SettingsError::InvalidUrl { reason },
            (Self::Invalid(reason), UrlKey::Listen) => SettingsError::ListenInvalidUrl { reason },
            (Self::SslMode(mode), UrlKey::Main) => SettingsError::SslModeRefused { mode },
            (Self::SslMode(mode), UrlKey::Listen) => SettingsError::ListenSslModeRefused { mode },
            (Self::DisablesTls, UrlKey::Main) => SettingsError::SslModeDisablesTls,
            (Self::DisablesTls, UrlKey::Listen) => SettingsError::ListenSslModeDisablesTls,
            (Self::ContradictsSkipVerify(mode), UrlKey::Main) => {
                SettingsError::SslModeContradictsSkipVerify { mode }
            }
            (Self::ContradictsSkipVerify(mode), UrlKey::Listen) => {
                SettingsError::ListenSslModeContradictsSkipVerify { mode }
            }
            (Self::UnixSocket, UrlKey::Main) => SettingsError::TlsOverUnixSocket,
            (Self::UnixSocket, UrlKey::Listen) => SettingsError::ListenTlsOverUnixSocket,
        }
    }
}

/// What the driver defaults to for the idle time before a keepalive probe, which a URL that sets none leaves.
const DRIVER_KEEPALIVE_IDLE: Duration = Duration::from_secs(7200);
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_RETRIES: u32 = 3;
/// The least user timeout ever set: at a tiny command timeout, four of them sit under what two lost
/// retransmits need on Linux's minimum retransmission timeout of 200 ms, and would kill a healthy connection.
const USER_TIMEOUT_FLOOR: Duration = Duration::from_secs(10);

/// Sets what the URL left unset, so that a connection to a peer that vanished, or whose data is never
/// acknowledged, is closed by the operating system within about a minute instead of two hours.
/// `command_timeout` is the base of the user timeout, four times as long and never under the ten-second floor.
fn keep_alive(config: &mut tokio_postgres::Config, command_timeout: Duration) {
    if config.get_keepalives_idle() == DRIVER_KEEPALIVE_IDLE {
        config.keepalives_idle(KEEPALIVE_IDLE);
    }
    if config.get_keepalives_interval().is_none() {
        config.keepalives_interval(KEEPALIVE_INTERVAL);
    }
    if config.get_keepalives_retries().is_none() {
        config.keepalives_retries(KEEPALIVE_RETRIES);
    }
    if config.get_tcp_user_timeout().is_none() {
        config.tcp_user_timeout(command_timeout.saturating_mul(4).max(USER_TIMEOUT_FLOOR));
    }
}

impl Target {
    /// The server `url` names. Whether connections to it use TLS is decided here and nowhere else: by the
    /// URL's `sslmode` (the driver does not know `verify-ca` and `verify-full`, so it is taken out of the URL
    /// before the driver reads it) and by `tls`, which when set forces TLS. Only `require`, `verify-ca` and
    /// `verify-full` ask for TLS; `prefer` and `allow` could fall back to plaintext, so they are refused
    /// unless `tls` forces TLS anyway.
    fn parse(
        url: &str,
        tls: Option<&PostgresTls>,
        command_timeout: Duration,
        key: UrlKey,
    ) -> Result<Self, SettingsError> {
        Self::decide(url, tls, command_timeout).map_err(|error| error.at(key))
    }

    /// `command_timeout` also bounds the connect and is the base of the user timeout.
    fn decide(
        url: &str,
        tls: Option<&PostgresTls>,
        command_timeout: Duration,
    ) -> Result<Self, TargetError> {
        if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
            return Err(TargetError::Scheme);
        }
        let (without_sslmode, sslmode) = take_sslmode(url);
        let asked = Asked::of(sslmode.as_deref());
        if let Asked::Verifies(mode) = &asked
            && tls.is_some_and(|tls| tls.server_check == ServerCheck::Skip)
        {
            return Err(TargetError::ContradictsSkipVerify(mode.clone()));
        }
        let secured = match (asked, tls.is_some()) {
            (Asked::Tls | Asked::Verifies(_), _) | (Asked::Unset, true) => true,
            (Asked::Unset | Asked::Plain, false) => false,
            (Asked::Plain, true) => return Err(TargetError::DisablesTls),
            (Asked::Refused(mode), forced) if forced && is_fallback(&mode) => true,
            (Asked::Refused(mode), _) => return Err(TargetError::SslMode(mode)),
        };
        let mut config = tokio_postgres::Config::from_str(&without_sslmode)
            .map_err(|error| TargetError::Invalid(error.to_string()))?;
        config.connect_timeout(command_timeout);
        keep_alive(&mut config, command_timeout);
        if !secured {
            config.ssl_mode(SslMode::Disable);
            return Ok(Self { config, tls: None });
        }
        if config
            .get_hosts()
            .iter()
            .any(|host| matches!(host, Host::Unix(_)))
        {
            return Err(TargetError::UnixSocket);
        }
        config.ssl_mode(SslMode::Require);
        Ok(Self {
            config,
            tls: Some(tls.cloned().unwrap_or_else(PostgresTls::system_roots)),
        })
    }
}

fn is_fallback(mode: &str) -> bool {
    matches!(mode, "prefer" | "allow")
}

/// `url` without its `sslmode` parameter, and the value that parameter had.
fn take_sslmode(url: &str) -> (String, Option<String>) {
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_owned(), None);
    };
    let mut kept = Vec::new();
    let mut mode = None;
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("sslmode", value)) => mode = Some(value.to_owned()),
            _ if pair.is_empty() => {}
            _ => kept.push(pair),
        }
    }
    if kept.is_empty() {
        (base.to_owned(), mode)
    } else {
        (format!("{base}?{}", kept.join("&")), mode)
    }
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("hosts", &self.config.get_hosts())
            .field("ports", &self.config.get_ports())
            .field("dbname", &self.config.get_dbname())
            .field("user", &self.config.get_user())
            .field("tls", &self.tls)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "settings_test.rs"]
mod settings_test;
