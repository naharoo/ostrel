//! What a caller needs to reach Ostrel: the endpoint, the token endpoint, the credentials a client
//! authenticates with and the roots its certificate is verified against. Every setting has an environment
//! variable, and a setting given in code wins over it.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::bounds::{Bounds, BoundsError};

pub use crate::assertion::{PrivateKey, PrivateKeyError};

/// Names the gateway a caller reaches, such as `http://ostrel.ostrel.svc:7700`.
pub const ENDPOINT: &str = "OSTREL_ENDPOINT";
/// Names the token endpoint a client obtains its access tokens from, when it is not the one the endpoint
/// serves.
pub const TOKEN_ENDPOINT: &str = "OSTREL_TOKEN_ENDPOINT";
/// Names the method a client authenticates with.
pub const AUTH: &str = "OSTREL_AUTH";
/// Names the file a federated client's assertion is projected into.
pub const CLIENT_ASSERTION_FILE: &str = "OSTREL_CLIENT_ASSERTION_FILE";
/// Names the client the caller authenticates as.
pub const CLIENT_ID: &str = "OSTREL_CLIENT_ID";
/// Holds the secret of a client that authenticates with one.
pub const CLIENT_SECRET: &str = "OSTREL_CLIENT_SECRET";
/// Holds the private JWK of a client that authenticates with `private_key_jwt`.
pub const PRIVATE_KEY: &str = "OSTREL_PRIVATE_KEY";
/// Names the file holding the private JWK of a client that authenticates with `private_key_jwt`.
pub const PRIVATE_KEY_FILE: &str = "OSTREL_PRIVATE_KEY_FILE";
/// Names the key in the assertions of a `private_key_jwt` client, instead of the `kid` of its JWK.
pub const KEY_ID: &str = "OSTREL_KEY_ID";
/// Names the file holding the certificate authority that signed the gateway's certificate.
pub const TLS_CA_FILE: &str = "OSTREL_TLS_CA_FILE";

/// Where a platform projects a federated client's assertion unless another file is named.
pub const DEFAULT_CLIENT_ASSERTION_FILE: &str = "/var/run/secrets/ostrel/token";

/// The path a gateway listener serves the token endpoint on.
const TOKEN_PATH: &str = "/oauth2/token";

/// The configuration of one client, with every setting resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Config {
    pub endpoint: Endpoint,
    pub token_endpoint: Endpoint,
    pub credentials: Credentials,
    /// The file holding the certificate authority that signed the gateway's certificate, which replaces the
    /// system roots. Only a TLS endpoint verifies a certificate at all. The file is read again every 30
    /// seconds, so a rotated authority is trusted by the rpcs that start after the change, and a file that
    /// cannot be used then leaves the authority in use. A file that holds no PEM certificate is refused when
    /// the client starts.
    pub certificate_authority: Option<PathBuf>,
    /// How long the client waits for a node and the largest message it takes from one.
    pub bounds: Bounds,
}

impl Config {
    /// A configuration built in code: the token endpoint is the one the gateway endpoint serves, and no
    /// certificate authority replaces the system roots.
    pub fn new(endpoint: Endpoint, credentials: Credentials) -> Self {
        Self {
            token_endpoint: endpoint.serving_tokens(),
            endpoint,
            credentials,
            certificate_authority: None,
            bounds: Bounds::default(),
        }
    }

    #[must_use]
    pub fn with_bounds(self, bounds: Bounds) -> Self {
        Self { bounds, ..self }
    }

    #[must_use]
    pub fn with_token_endpoint(self, token_endpoint: Endpoint) -> Self {
        Self {
            token_endpoint,
            ..self
        }
    }

    #[must_use]
    pub fn with_certificate_authority(self, file: PathBuf) -> Self {
        Self {
            certificate_authority: Some(file),
            ..self
        }
    }

    /// The configuration of this process, every setting from its environment variable.
    pub fn from_env() -> Result<Self, ConfigError> {
        Settings::default().resolve(&Environment::PROCESS)
    }
}

/// The settings given in code, each winning over the environment variable of the same setting.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Settings {
    pub endpoint: Option<Endpoint>,
    pub token_endpoint: Option<Endpoint>,
    pub auth: Option<AuthMethod>,
    pub client_assertion_file: Option<PathBuf>,
    pub client_id: Option<ClientId>,
    pub client_secret: Option<ClientSecret>,
    pub private_key: Option<PrivateKey>,
    pub private_key_file: Option<PathBuf>,
    pub key_id: Option<String>,
    pub certificate_authority: Option<PathBuf>,
    pub bounds: Option<Bounds>,
}

/// Where the settings that were not given in code are read from; the process's own environment in
/// production.
pub struct Environment<'a> {
    pub var: &'a dyn Fn(&str) -> Option<OsString>,
    pub file_exists: &'a dyn Fn(&Path) -> bool,
    pub read_file: &'a dyn Fn(&Path) -> io::Result<String>,
}

impl Environment<'static> {
    pub const PROCESS: Self = Self {
        var: &process_var,
        file_exists: &process_file_exists,
        read_file: &process_read_file,
    };
}

fn process_var(key: &str) -> Option<OsString> {
    std::env::var_os(key)
}

fn process_file_exists(path: &Path) -> bool {
    path.exists()
}

fn process_read_file(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path)
}

impl Environment<'_> {
    /// The value of a setting's environment variable. A variable that is set to nothing, or to something
    /// that is not text, is a mistake rather than an unset setting.
    fn setting(&self, key: &'static str) -> Result<Option<String>, ConfigError> {
        let Some(value) = (self.var)(key) else {
            return Ok(None);
        };
        let value = value
            .into_string()
            .map_err(|_not_text| ConfigError::NotUnicode { key })?;
        if value.is_empty() {
            return Err(ConfigError::Empty { key });
        }
        Ok(Some(value))
    }

    /// The value of a setting that names an endpoint.
    fn endpoint(&self, key: &'static str) -> Result<Option<Endpoint>, ConfigError> {
        self.setting(key)?
            .map(|value| {
                value
                    .parse()
                    .map_err(|error| ConfigError::MalformedEndpoint { key, error })
            })
            .transpose()
    }

    /// The value of a setting that names a client.
    fn client_id(&self, key: &'static str) -> Result<Option<ClientId>, ConfigError> {
        self.setting(key)?
            .map(|value| {
                value
                    .parse()
                    .map_err(|error| ConfigError::MalformedClientId { key, error })
            })
            .transpose()
    }
}

/// Why a client cannot be configured.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    #[error("`{ENDPOINT}` is required and names the gateway a caller reaches")]
    EndpointMissing,
    #[error("`{key}` is set to nothing")]
    Empty { key: &'static str },
    #[error("`{key}` is not text")]
    NotUnicode { key: &'static str },
    #[error("`{key}` is no endpoint: {error}")]
    MalformedEndpoint {
        key: &'static str,
        error: EndpointError,
    },
    #[error("`{key}` is no client id: {error}")]
    MalformedClientId {
        key: &'static str,
        error: ClientIdError,
    },
    #[error(transparent)]
    Bounds(#[from] BoundsError),
    #[error("`{AUTH}` {0}")]
    UnknownAuthMethod(#[from] UnknownAuthMethod),
    #[error(
        "no client authentication method: set `{AUTH}`, or project a client assertion into `{}`",
        assertion_file.display()
    )]
    NoAuthMethod { assertion_file: PathBuf },
    #[error(
        "`private_key_jwt` needs the client's private JWK, in `{PRIVATE_KEY}` or `{PRIVATE_KEY_FILE}`"
    )]
    PrivateKeyMissing,
    #[error("`{PRIVATE_KEY}` and `{PRIVATE_KEY_FILE}` are both set; set one of them")]
    PrivateKeyTwice,
    #[error("cannot read the private key from `{}`: {}", path.display(), io::Error::from(*kind))]
    PrivateKeyFileUnreadable { path: PathBuf, kind: io::ErrorKind },
    #[error("the private key in {origin} is unusable: {error}")]
    PrivateKeyMalformed {
        origin: String,
        error: PrivateKeyError,
    },
    #[error("`client_secret` needs the id of the client it belongs to, in `{CLIENT_ID}`")]
    ClientIdMissing,
    #[error("`client_secret` needs the client's secret, in `{CLIENT_SECRET}`")]
    ClientSecretMissing,
}

impl Settings {
    /// The configuration these settings and `environment` describe together.
    pub fn resolve(&self, environment: &Environment<'_>) -> Result<Config, ConfigError> {
        let endpoint = match self.endpoint.clone() {
            Some(endpoint) => endpoint,
            None => environment
                .endpoint(ENDPOINT)?
                .ok_or(ConfigError::EndpointMissing)?,
        };
        let token_endpoint = match self.token_endpoint.clone() {
            Some(endpoint) => endpoint,
            None => environment
                .endpoint(TOKEN_ENDPOINT)?
                .unwrap_or_else(|| endpoint.serving_tokens()),
        };
        let certificate_authority = match self.certificate_authority.clone() {
            Some(path) => Some(path),
            None => environment.setting(TLS_CA_FILE)?.map(PathBuf::from),
        };
        let bounds = self.bounds.unwrap_or_default();
        bounds.check()?;
        Ok(Config {
            endpoint,
            token_endpoint,
            credentials: self.credentials(environment)?,
            certificate_authority,
            bounds,
        })
    }

    /// What the client authenticates with, by the method it named or by the assertion a platform projected
    /// for it.
    fn credentials(&self, environment: &Environment<'_>) -> Result<Credentials, ConfigError> {
        let assertion_file = match self.client_assertion_file.clone() {
            Some(path) => path,
            None => environment.setting(CLIENT_ASSERTION_FILE)?.map_or_else(
                || PathBuf::from(DEFAULT_CLIENT_ASSERTION_FILE),
                PathBuf::from,
            ),
        };
        let named = match self.auth {
            Some(method) => Some(method),
            None => environment
                .setting(AUTH)?
                .map(|value| value.parse())
                .transpose()?,
        };
        let method = match named {
            Some(method) => method,
            None if (environment.file_exists)(&assertion_file) => AuthMethod::Federation,
            None => return Err(ConfigError::NoAuthMethod { assertion_file }),
        };
        let client_id = match self.client_id.clone() {
            Some(client_id) => Some(client_id),
            None => environment.client_id(CLIENT_ID)?,
        };
        match method {
            AuthMethod::Federation => Ok(Credentials::Federation {
                assertion_file,
                client_id,
            }),
            AuthMethod::ClientSecret => Ok(Credentials::ClientSecret {
                client_id: client_id.ok_or(ConfigError::ClientIdMissing)?,
                secret: self.client_secret(environment)?,
            }),
            AuthMethod::PrivateKeyJwt => Ok(Credentials::PrivateKeyJwt {
                client_id: client_id.ok_or(ConfigError::ClientIdMissing)?,
                key: self.private_key(environment)?,
            }),
        }
    }

    /// The key of a `private_key_jwt` client: the one given in code, else the one in the variable or the file the
    /// environment names, named by `OSTREL_KEY_ID` where that is set.
    fn private_key(&self, environment: &Environment<'_>) -> Result<PrivateKey, ConfigError> {
        let key = match (self.private_key.clone(), self.private_key_file.clone()) {
            (Some(key), _) => key,
            (None, Some(path)) => Self::key_in_file(environment, &path)?,
            (None, None) => {
                let text = environment.setting(PRIVATE_KEY)?;
                let file = environment.setting(PRIVATE_KEY_FILE)?;
                match (text, file) {
                    (Some(_), Some(_)) => return Err(ConfigError::PrivateKeyTwice),
                    (Some(text), None) => PrivateKey::from_jwk(&text).map_err(|error| {
                        ConfigError::PrivateKeyMalformed {
                            origin: format!("`{PRIVATE_KEY}`"),
                            error,
                        }
                    })?,
                    (None, Some(path)) => Self::key_in_file(environment, Path::new(&path))?,
                    (None, None) => return Err(ConfigError::PrivateKeyMissing),
                }
            }
        };
        let key_id = match self.key_id.clone() {
            Some(key_id) => Some(key_id),
            None => environment.setting(KEY_ID)?,
        };
        Ok(match key_id {
            Some(key_id) => key.with_key_id(key_id),
            None => key,
        })
    }

    fn key_in_file(environment: &Environment<'_>, path: &Path) -> Result<PrivateKey, ConfigError> {
        let text = (environment.read_file)(path).map_err(|error| {
            ConfigError::PrivateKeyFileUnreadable {
                path: path.to_path_buf(),
                kind: error.kind(),
            }
        })?;
        PrivateKey::from_jwk(&text).map_err(|error| ConfigError::PrivateKeyMalformed {
            origin: format!("`{}`", path.display()),
            error,
        })
    }

    fn client_secret(&self, environment: &Environment<'_>) -> Result<ClientSecret, ConfigError> {
        match self.client_secret.clone() {
            Some(secret) => Ok(secret),
            None => environment
                .setting(CLIENT_SECRET)?
                .map(ClientSecret::new)
                .ok_or(ConfigError::ClientSecretMissing),
        }
    }
}

/// How a client authenticates at the token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuthMethod {
    /// A client assertion a platform projects into a file, which a trusted external issuer signed.
    Federation,
    /// The client's own secret.
    ClientSecret,
    /// An assertion the client signs with its own key.
    PrivateKeyJwt,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "is `{value}`, which is no client authentication method; use `federation`, `client_secret` or `private_key_jwt`"
)]
pub struct UnknownAuthMethod {
    pub value: String,
}

impl AuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Federation => "federation",
            Self::ClientSecret => "client_secret",
            Self::PrivateKeyJwt => "private_key_jwt",
        }
    }
}

impl FromStr for AuthMethod {
    type Err = UnknownAuthMethod;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [Self::Federation, Self::ClientSecret, Self::PrivateKeyJwt]
            .into_iter()
            .find(|method| method.as_str() == text)
            .ok_or_else(|| UnknownAuthMethod {
                value: text.to_owned(),
            })
    }
}

impl fmt::Display for AuthMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a client proves its identity with at the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Credentials {
    /// A client assertion read from `assertion_file` at every token request, since a platform reprojects it
    /// before it expires.
    Federation {
        assertion_file: PathBuf,
        client_id: Option<ClientId>,
    },
    ClientSecret {
        client_id: ClientId,
        secret: ClientSecret,
    },
    /// An assertion the client signs with `key` at every token request, naming the token endpoint.
    PrivateKeyJwt {
        client_id: ClientId,
        key: PrivateKey,
    },
}

/// Identifies the client a caller authenticates as, e.g. `system:serviceaccount:payments:billing-worker`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ClientIdError {
    #[error("a client id is empty")]
    Empty,
    #[error("a client id contains whitespace")]
    ContainsWhitespace,
}

impl ClientId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ClientId {
    type Err = ClientIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Err(ClientIdError::Empty);
        }
        if text.chars().any(char::is_whitespace) {
            return Err(ClientIdError::ContainsWhitespace);
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The secret of a client that authenticates with one. Never printed, so it cannot reach a log through a
/// configuration that was formatted for debugging.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientSecret(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ClientSecretError {
    #[error("a client secret is empty")]
    Empty,
}

impl ClientSecret {
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The secret an environment variable holds, which is set and therefore not empty.
    fn new(secret: String) -> Self {
        Self(secret)
    }
}

impl TryFrom<String> for ClientSecret {
    type Error = ClientSecretError;

    fn try_from(secret: String) -> Result<Self, Self::Error> {
        if secret.is_empty() {
            return Err(ClientSecretError::Empty);
        }
        Ok(Self(secret))
    }
}

impl fmt::Debug for ClientSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClientSecret(<redacted>)")
    }
}

/// The address of a gateway listener, or of the token endpoint it serves: an absolute `http` or `https` URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    text: String,
    tls: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EndpointError {
    #[error("an endpoint is empty")]
    Empty,
    #[error("an endpoint is no uri")]
    Malformed,
    #[error("an endpoint must name the scheme `http` or `https`")]
    SchemeMissing,
    #[error("`{scheme}` is no endpoint scheme; use `http` or `https`")]
    SchemeUnknown { scheme: String },
    #[error("an endpoint must name a host")]
    HostMissing,
}

impl Endpoint {
    const HTTP: &'static str = "http";
    const HTTPS: &'static str = "https";

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the connection is TLS, and the gateway's certificate therefore verified.
    pub fn is_tls(&self) -> bool {
        self.tls
    }

    /// The token endpoint this endpoint serves, which a client uses unless it was given another one.
    #[must_use]
    pub fn serving_tokens(&self) -> Self {
        Self {
            text: format!("{}{TOKEN_PATH}", self.text.trim_end_matches('/')),
            tls: self.tls,
        }
    }
}

impl FromStr for Endpoint {
    type Err = EndpointError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Err(EndpointError::Empty);
        }
        let uri: http::Uri = text.parse().map_err(|_no_uri| EndpointError::Malformed)?;
        let scheme = uri.scheme_str().ok_or(EndpointError::SchemeMissing)?;
        let tls = match scheme {
            Self::HTTP => false,
            Self::HTTPS => true,
            unknown => {
                return Err(EndpointError::SchemeUnknown {
                    scheme: unknown.to_owned(),
                });
            }
        };
        if uri.host().is_none_or(str::is_empty) {
            return Err(EndpointError::HostMissing);
        }
        Ok(Self {
            text: uri.to_string(),
            tls,
        })
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
#[path = "config_test.rs"]
mod config_test;
