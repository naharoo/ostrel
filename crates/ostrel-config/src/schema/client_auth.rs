use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};

use super::auth::default_clock_skew;
use crate::secret::{SecretKeys, deserialize_checked, serialize_secret};
use crate::{CelExpression, ConfigDuration, ParseError, SecretRef, SecretReferenceError};

/// The path of the token endpoint, under the issuer unless `auth.client.token_endpoint` is set.
pub const TOKEN_ENDPOINT_PATH: &str = "/oauth2/token";

/// `auth.client`: Ostrel as the OAuth authorization server for Clients, and the client registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientAuthConfig {
    /// `iss` of issued tokens.
    pub issuer: String,
    /// Unset means `issuer` + [`TOKEN_ENDPOINT_PATH`]; read it through [`ClientAuthConfig::token_endpoint`].
    pub token_endpoint: Option<String>,
    /// Unset means the cluster name; read it through [`ClientAuthConfig::audience`].
    pub audience: Option<String>,
    pub token_ttl: ConfigDuration,
    /// The steady rate of the token endpoint's node-local limits, per source address and per `client_id`.
    pub token_rate_per_second: u32,
    /// How many token requests the limits admit at one instant.
    pub token_burst: u32,
    pub signing_keys: SecretRef,
    pub federation: Vec<FederationEntry>,
    pub clients: Vec<ClientEntry>,
    /// Glob patterns of extra client registry files, each a YAML list of clients.
    pub clients_files: Vec<String>,
}

impl ClientAuthConfig {
    pub fn audience<'a>(&'a self, cluster_name: &'a str) -> &'a str {
        self.audience.as_deref().unwrap_or(cluster_name)
    }

    pub fn token_endpoint(&self) -> String {
        self.token_endpoint.clone().unwrap_or_else(|| {
            format!("{}{TOKEN_ENDPOINT_PATH}", self.issuer.trim_end_matches('/'))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientAuthKeys {
    issuer: String,
    #[serde(default)]
    token_endpoint: Option<String>,
    #[serde(default)]
    audience: Option<String>,
    #[serde(default = "default_token_ttl")]
    token_ttl: ConfigDuration,
    #[serde(default = "default_token_rate_per_second")]
    token_rate_per_second: u32,
    #[serde(default = "default_token_burst")]
    token_burst: u32,
    #[serde(default)]
    signing_keys: Option<IgnoredAny>,
    #[serde(default)]
    signing_keys_env: Option<String>,
    #[serde(default)]
    signing_keys_file: Option<PathBuf>,
    #[serde(default)]
    federation: Vec<FederationEntry>,
    #[serde(default)]
    clients: Vec<ClientEntry>,
    #[serde(default)]
    clients_files: Vec<String>,
}

const fn default_token_ttl() -> ConfigDuration {
    ConfigDuration::from_mins(15)
}

const fn default_token_rate_per_second() -> u32 {
    20
}

const fn default_token_burst() -> u32 {
    40
}

impl TryFrom<ClientAuthKeys> for ClientAuthConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: ClientAuthKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            issuer: keys.issuer,
            token_endpoint: keys.token_endpoint,
            audience: keys.audience,
            token_ttl: keys.token_ttl,
            token_rate_per_second: keys.token_rate_per_second,
            token_burst: keys.token_burst,
            signing_keys: SecretKeys::new(
                keys.signing_keys,
                keys.signing_keys_env,
                keys.signing_keys_file,
            )
            .required("signing_keys")?,
            federation: keys.federation,
            clients: keys.clients,
            clients_files: keys.clients_files,
        })
    }
}

/// A trusted external issuer of client assertions, mapped to a client id by CEL.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FederationEntry {
    pub name: String,
    pub issuer: String,
    #[serde(default)]
    pub jwks_uri: Option<String>,
    #[serde(default)]
    pub jwks_ca_file: Option<PathBuf>,
    /// Read on every JWKS fetch, so it is a file path rather than a secret reference.
    #[serde(default)]
    pub jwks_bearer_token_file: Option<PathBuf>,
    pub audience: String,
    /// CEL bool expression over `claims`.
    #[serde(default)]
    pub condition: Option<CelExpression>,
    /// CEL string expression over `claims`.
    pub client_id: CelExpression,
    #[serde(default = "default_clock_skew")]
    pub clock_skew: ConfigDuration,
}

/// One Client of the client registry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClientEntry {
    pub id: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub methods: ClientMethods,
}

const fn enabled() -> bool {
    true
}

/// How a Client may authenticate at the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClientMethods {
    /// Names of federation entries.
    pub federation: Vec<String>,
    pub client_secret: Option<ClientSecretMethod>,
    pub private_key_jwt: Option<PrivateKeyJwtMethod>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSecretMethod {
    pub hash: ClientSecretHash,
}

/// An argon2id PHC hash of a client secret. Hashes are not secrets, so they may be inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientSecretHash {
    Inline(String),
    Reference(SecretRef),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientSecretKeys {
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    hash_env: Option<String>,
    #[serde(default)]
    hash_file: Option<PathBuf>,
}

impl TryFrom<ClientSecretKeys> for ClientSecretMethod {
    type Error = SecretReferenceError;

    fn try_from(keys: ClientSecretKeys) -> Result<Self, Self::Error> {
        let reference = SecretKeys::new(None, keys.hash_env, keys.hash_file)
            .optional("hash")
            .map_err(|error| match error {
                SecretReferenceError::BothSet { .. } => SecretReferenceError::HashAmbiguous,
                other @ (SecretReferenceError::Inline { .. }
                | SecretReferenceError::Missing { .. }
                | SecretReferenceError::EmptyEnvName { .. }
                | SecretReferenceError::EmptyFilePath { .. }
                | SecretReferenceError::HashAmbiguous
                | SecretReferenceError::HashMissing
                | SecretReferenceError::ShardsBesideUrl
                | SecretReferenceError::SharedOption { .. }) => other,
            })?;
        let hash = match (keys.hash, reference) {
            (Some(_), Some(_)) => return Err(SecretReferenceError::HashAmbiguous),
            (Some(inline), None) => ClientSecretHash::Inline(inline),
            (None, Some(reference)) => ClientSecretHash::Reference(reference),
            (None, None) => return Err(SecretReferenceError::HashMissing),
        };
        Ok(Self { hash })
    }
}

/// The public keys a Client's assertions are verified with: an inline JWKS document, or the URL one is fetched
/// from. Public keys are not secrets, so the document may be inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivateKeyJwtMethod {
    Jwks(serde_json::Value),
    JwksUri(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrivateKeyJwtKeys {
    #[serde(default)]
    jwks: Option<serde_json::Value>,
    #[serde(default)]
    jwks_uri: Option<String>,
}

impl<'de> Deserialize<'de> for PrivateKeyJwtMethod {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let keys = PrivateKeyJwtKeys::deserialize(deserializer)?;
        match (keys.jwks, keys.jwks_uri) {
            (Some(jwks), None) => Ok(Self::Jwks(jwks)),
            (None, Some(jwks_uri)) => Ok(Self::JwksUri(jwks_uri)),
            (Some(_), Some(_)) | (None, None) => Err(serde::de::Error::invalid_value(
                serde::de::Unexpected::Map,
                &"exactly one of `jwks` or `jwks_uri`",
            )),
        }
    }
}

impl Serialize for PrivateKeyJwtMethod {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            Self::Jwks(jwks) => map.serialize_entry("jwks", jwks)?,
            Self::JwksUri(jwks_uri) => map.serialize_entry("jwks_uri", jwks_uri)?,
        }
        map.end()
    }
}

/// Parses one extra client registry file (a YAML list of clients, see `auth.client.clients_files`).
pub fn parse_client_registry(yaml: &str) -> Result<Vec<ClientEntry>, ParseError> {
    crate::yaml::from_yaml_str(yaml)
}

impl<'de> Deserialize<'de> for ClientAuthConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, ClientAuthKeys, Self>(deserializer)
    }
}

impl<'de> Deserialize<'de> for ClientSecretMethod {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, ClientSecretKeys, Self>(deserializer)
    }
}

impl Serialize for ClientAuthConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            issuer,
            token_endpoint,
            audience,
            token_ttl,
            token_rate_per_second,
            token_burst,
            signing_keys,
            federation,
            clients,
            clients_files,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("issuer", issuer)?;
        map.serialize_entry("token_endpoint", token_endpoint)?;
        map.serialize_entry("audience", audience)?;
        map.serialize_entry("token_ttl", token_ttl)?;
        map.serialize_entry("token_rate_per_second", token_rate_per_second)?;
        map.serialize_entry("token_burst", token_burst)?;
        serialize_secret(&mut map, "signing_keys", signing_keys)?;
        map.serialize_entry("federation", federation)?;
        map.serialize_entry("clients", clients)?;
        map.serialize_entry("clients_files", clients_files)?;
        map.end()
    }
}

const INLINE_HASH_MARKER: &str = "inline:sha256:";

/// What a rendering of the config shows of an inline hash: a digest of it, so a changed hash is a changed
/// config and nothing offline-guessable is served. A marker renders to itself.
fn inline_hash_marker(hash: &str) -> String {
    if hash.starts_with(INLINE_HASH_MARKER) {
        return hash.to_owned();
    }
    let mut marker = String::from(INLINE_HASH_MARKER);
    for byte in Sha256::digest(hash.as_bytes()) {
        // Writing to a String cannot fail.
        let _infallible = write!(marker, "{byte:02x}");
    }
    marker
}

impl Serialize for ClientSecretMethod {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self { hash } = self;
        let mut map = serializer.serialize_map(None)?;
        match hash {
            ClientSecretHash::Inline(hash) => {
                map.serialize_entry("hash", &inline_hash_marker(hash))?;
            }
            ClientSecretHash::Reference(reference) => {
                serialize_secret(&mut map, "hash", reference)?;
            }
        }
        map.end()
    }
}

#[cfg(test)]
#[path = "client_auth_test.rs"]
mod client_auth_test;
