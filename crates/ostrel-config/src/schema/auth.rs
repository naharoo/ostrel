use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::client_auth::ClientAuthConfig;
use crate::secret::{SecretKeys, deserialize_checked, serialize_optional_secret};
use crate::{CelExpression, ConfigDuration, SecretRef, SecretReferenceError};

/// `auth`. Absent Client, User or Control auth sections leave that surface unconfigured.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthConfig {
    pub client: Option<ClientAuthConfig>,
    pub user: Option<UserAuthConfig>,
    pub control: Option<ControlAuthConfig>,
    pub authz: AuthzDefaults,
    pub cel: CelLimitsConfig,
    pub token_cache: TokenCacheConfig,
}

/// `auth.authz`: rules for ops whose contract defines none.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthzDefaults {
    pub default_call: CelExpression,
    pub default_serve: CelExpression,
    pub default_cancel: CelExpression,
}

impl Default for AuthzDefaults {
    fn default() -> Self {
        Self {
            default_call: CelExpression::new("false"),
            default_serve: CelExpression::new("false"),
            default_cancel: CelExpression::new(
                "(caller.client.id != \"\" && caller.client.id == call.client_id) || (caller.scope != \"\" && caller.scope == call.scope)",
            ),
        }
    }
}

impl AuthzDefaults {
    /// Defaults that allow every call, serve and cancel, for the one place that runs without authorization.
    pub fn allow_all() -> Self {
        Self {
            default_call: CelExpression::new("true"),
            default_serve: CelExpression::new("true"),
            default_cancel: CelExpression::new("true"),
        }
    }
}

/// `auth.cel`: limits on every CEL expression.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CelLimitsConfig {
    pub max_expression_length: u32,
    /// Evaluation cost units.
    pub max_cost: u64,
    pub eval_timeout: ConfigDuration,
}

impl Default for CelLimitsConfig {
    fn default() -> Self {
        Self {
            max_expression_length: 4096,
            max_cost: 100_000,
            eval_timeout: ConfigDuration::from_millis(10),
        }
    }
}

/// `auth.token_cache`: the tokens whose signature a node verified and does not verify again.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TokenCacheConfig {
    /// How many tokens are kept, each no longer than its `exp`; zero verifies every token on every request.
    pub capacity: u32,
}

impl Default for TokenCacheConfig {
    fn default() -> Self {
        Self { capacity: 1024 }
    }
}

/// `auth.user`: external OIDC issuers of on-behalf-of user tokens.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserAuthConfig {
    pub issuers: Vec<TokenIssuer>,
    pub jwks: JwksConfig,
}

/// An external token issuer whose claims are mapped to Attributes; used by User and Control auth.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TokenIssuer {
    pub name: String,
    pub issuer: String,
    /// Absent means OIDC discovery.
    #[serde(default)]
    pub jwks_uri: Option<String>,
    pub audiences: Vec<String>,
    #[serde(default = "default_algorithms")]
    pub algorithms: Vec<SigningAlgorithm>,
    #[serde(default = "default_clock_skew")]
    pub clock_skew: ConfigDuration,
    /// Attribute name to CEL expression over `claims`.
    #[serde(default)]
    pub attributes: BTreeMap<String, CelExpression>,
    #[serde(default)]
    pub required_attributes: Vec<String>,
}

fn default_algorithms() -> Vec<SigningAlgorithm> {
    vec![
        SigningAlgorithm::Rs256,
        SigningAlgorithm::Ps256,
        SigningAlgorithm::Es256,
        SigningAlgorithm::EdDsa,
    ]
}

pub(super) const fn default_clock_skew() -> ConfigDuration {
    ConfigDuration::from_secs(30)
}

config_enum! {
    /// JWS algorithms accepted for externally issued tokens. `none` and HMAC algorithms do not exist here
    /// so they cannot be configured.
    pub enum SigningAlgorithm {
        Rs256 = "RS256",
        Rs384 = "RS384",
        Rs512 = "RS512",
        Ps256 = "PS256",
        Ps384 = "PS384",
        Ps512 = "PS512",
        Es256 = "ES256",
        Es384 = "ES384",
        EdDsa = "EdDSA",
    }
}

/// `auth.user.jwks`: key-set fetching for user token issuers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct JwksConfig {
    pub refresh_interval: ConfigDuration,
    /// Minimum time between refetches on an unknown `kid`, per issuer.
    pub min_refetch_interval: ConfigDuration,
    pub fetch_timeout: ConfigDuration,
}

impl Default for JwksConfig {
    fn default() -> Self {
        Self {
            refresh_interval: ConfigDuration::from_mins(10),
            min_refetch_interval: ConfigDuration::from_secs(30),
            fetch_timeout: ConfigDuration::from_secs(5),
        }
    }
}

/// `auth.control`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ControlAuthConfig {
    pub issuers: Vec<TokenIssuer>,
    pub roles: ControlRoles,
    pub ui: Option<ControlUiLogin>,
    pub cli: Option<ControlCliLogin>,
}

/// CEL bool expressions over `control`; an absent role is held by nobody.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ControlRoles {
    pub viewer: Option<CelExpression>,
    pub operator: Option<CelExpression>,
    pub admin: Option<CelExpression>,
}

/// `auth.control.ui`: the UI's OIDC login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlUiLogin {
    /// Name of a Control auth issuer.
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<SecretRef>,
    pub scopes: Vec<String>,
    pub redirect_path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlUiLoginKeys {
    issuer: String,
    client_id: String,
    #[serde(default)]
    client_secret: Option<IgnoredAny>,
    #[serde(default)]
    client_secret_env: Option<String>,
    #[serde(default)]
    client_secret_file: Option<PathBuf>,
    #[serde(default = "default_ui_scopes")]
    scopes: Vec<String>,
    #[serde(default = "default_redirect_path")]
    redirect_path: String,
}

fn default_ui_scopes() -> Vec<String> {
    vec!["openid".to_owned()]
}

fn default_redirect_path() -> String {
    "/ui/auth/callback".to_owned()
}

impl TryFrom<ControlUiLoginKeys> for ControlUiLogin {
    type Error = SecretReferenceError;

    fn try_from(keys: ControlUiLoginKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            issuer: keys.issuer,
            client_id: keys.client_id,
            client_secret: SecretKeys::new(
                keys.client_secret,
                keys.client_secret_env,
                keys.client_secret_file,
            )
            .optional("client_secret")?,
            scopes: keys.scopes,
            redirect_path: keys.redirect_path,
        })
    }
}

/// `auth.control.cli`: the CLI's public OIDC client.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ControlCliLogin {
    /// Name of a Control auth issuer.
    pub issuer: String,
    pub client_id: String,
    /// The scopes the device authorization asks for.
    #[serde(default = "default_cli_scopes")]
    pub scopes: Vec<String>,
    /// The audience an issuer takes as a request parameter (Auth0's `audience`), which the CLI sends with the
    /// device authorization or the authorization request. Absent where the audience comes with a scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
}

fn default_cli_scopes() -> Vec<String> {
    vec!["openid".to_owned()]
}

impl<'de> Deserialize<'de> for ControlUiLogin {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, ControlUiLoginKeys, Self>(deserializer)
    }
}

impl Serialize for ControlUiLogin {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            issuer,
            client_id,
            client_secret,
            scopes,
            redirect_path,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("issuer", issuer)?;
        map.serialize_entry("client_id", client_id)?;
        serialize_optional_secret(&mut map, "client_secret", client_secret.as_ref())?;
        map.serialize_entry("scopes", scopes)?;
        map.serialize_entry("redirect_path", redirect_path)?;
        map.end()
    }
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
