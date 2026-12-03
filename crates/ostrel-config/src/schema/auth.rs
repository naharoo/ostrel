use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};

use super::client_auth::ClientAuthConfig;
use crate::secret::{SecretKeys, deserialize_checked};
use crate::{CelExpression, SecretRef, SecretReferenceError};

/// `auth`. Absent Client, User or Control auth sections leave that surface unconfigured.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthConfig {
    pub client: Option<ClientAuthConfig>,
    pub user: Option<UserAuthConfig>,
    pub control: Option<ControlAuthConfig>,
    pub authz: AuthzDefaults,
    pub cel: CelLimits,
}

/// `auth.authz`: rules for ops whose contract defines none.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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

/// `auth.cel`: limits on every CEL expression.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CelLimits {
    pub max_expression_length: u32,
    /// Evaluation cost units.
    pub max_cost: u64,
    #[serde(with = "crate::duration")]
    pub eval_timeout: Duration,
}

impl Default for CelLimits {
    fn default() -> Self {
        Self {
            max_expression_length: 4096,
            max_cost: 100_000,
            eval_timeout: Duration::from_millis(10),
        }
    }
}

/// `auth.user`: external OIDC issuers of on-behalf-of user tokens.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserAuthConfig {
    pub issuers: Vec<TokenIssuer>,
    pub jwks: JwksConfig,
}

/// An external token issuer whose claims are mapped to Attributes; used by User and Control auth.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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
    #[serde(default = "default_clock_skew", with = "crate::duration")]
    pub clock_skew: Duration,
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

pub(super) const fn default_clock_skew() -> Duration {
    Duration::from_secs(30)
}

/// JWS algorithms accepted for externally issued tokens. `none` and HMAC algorithms do not exist here
/// so they cannot be configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum SigningAlgorithm {
    #[serde(rename = "RS256")]
    Rs256,
    #[serde(rename = "RS384")]
    Rs384,
    #[serde(rename = "RS512")]
    Rs512,
    #[serde(rename = "PS256")]
    Ps256,
    #[serde(rename = "PS384")]
    Ps384,
    #[serde(rename = "PS512")]
    Ps512,
    #[serde(rename = "ES256")]
    Es256,
    #[serde(rename = "ES384")]
    Es384,
    #[serde(rename = "EdDSA")]
    EdDsa,
}

/// `auth.user.jwks`: key-set fetching for user token issuers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JwksConfig {
    #[serde(with = "crate::duration")]
    pub refresh_interval: Duration,
    /// Minimum time between refetches on an unknown `kid`, per issuer.
    #[serde(with = "crate::duration")]
    pub min_refetch_interval: Duration,
    #[serde(with = "crate::duration")]
    pub fetch_timeout: Duration,
}

impl Default for JwksConfig {
    fn default() -> Self {
        Self {
            refresh_interval: Duration::from_mins(10),
            min_refetch_interval: Duration::from_secs(30),
            fetch_timeout: Duration::from_secs(5),
        }
    }
}

/// `auth.control`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ControlAuthConfig {
    pub issuers: Vec<TokenIssuer>,
    pub roles: ControlRoles,
    pub ui: Option<ControlUiLogin>,
    pub cli: Option<ControlCliLogin>,
}

/// CEL bool expressions over `control`; an absent role is held by nobody.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlCliLogin {
    /// Name of a Control auth issuer.
    pub issuer: String,
    pub client_id: String,
}

impl<'de> Deserialize<'de> for ControlUiLogin {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, ControlUiLoginKeys, Self>(deserializer)
    }
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
