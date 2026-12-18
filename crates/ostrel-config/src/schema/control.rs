use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::secret::{SecretKeys, deserialize_checked, serialize_optional_secret};
use crate::{Cidr, ConfigDuration, HostPort, SecretRef, SecretReferenceError};

/// `control`: the control port serving the Admin API, UI and MCP endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ControlConfig {
    pub bind: HostPort,
    /// Base of OIDC redirects; required when the UI is enabled.
    pub public_url: Option<String>,
    pub ui: UiConfig,
    pub mcp: McpConfig,
    pub session: ControlSessionConfig,
    /// Networks of proxies whose `X-Forwarded-For` names the client of a request to the control port: for the
    /// audit record's `ip`, the refusal log and the limit on refused credentials. Empty trusts none.
    pub trusted_proxies: Vec<Cidr>,
}

impl Default for ControlConfig {
    fn default() -> Self {
        Self {
            bind: HostPort::all_interfaces(7790),
            public_url: None,
            ui: UiConfig::default(),
            mcp: McpConfig::default(),
            session: ControlSessionConfig::default(),
            trusted_proxies: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    /// On by default; a node whose control port asks a token then needs `control.public_url`, `control.session`
    /// and `auth.control.ui`, and a node that wants none sets this to false.
    pub enabled: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpConfig {
    pub enabled: bool,
    pub allow_writes: bool,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_writes: false,
        }
    }
}

/// `control.session`: the UI session cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlSessionConfig {
    pub cookie_key: Option<SecretRef>,
    pub ttl: ConfigDuration,
}

const DEFAULT_SESSION_TTL: ConfigDuration = ConfigDuration::from_hours(8);

impl Default for ControlSessionConfig {
    fn default() -> Self {
        Self {
            cookie_key: None,
            ttl: DEFAULT_SESSION_TTL,
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ControlSessionKeys {
    cookie_key: Option<IgnoredAny>,
    cookie_key_env: Option<String>,
    cookie_key_file: Option<PathBuf>,
    ttl: ConfigDuration,
}

impl Default for ControlSessionKeys {
    fn default() -> Self {
        Self {
            cookie_key: None,
            cookie_key_env: None,
            cookie_key_file: None,
            ttl: DEFAULT_SESSION_TTL,
        }
    }
}

impl TryFrom<ControlSessionKeys> for ControlSessionConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: ControlSessionKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            cookie_key: SecretKeys::new(keys.cookie_key, keys.cookie_key_env, keys.cookie_key_file)
                .optional("cookie_key")?,
            ttl: keys.ttl,
        })
    }
}

impl<'de> Deserialize<'de> for ControlSessionConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, ControlSessionKeys, Self>(deserializer)
    }
}

impl Serialize for ControlSessionConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self { cookie_key, ttl } = self;
        let mut map = serializer.serialize_map(None)?;
        serialize_optional_secret(&mut map, "cookie_key", cookie_key.as_ref())?;
        map.serialize_entry("ttl", ttl)?;
        map.end()
    }
}

#[cfg(test)]
#[path = "control_test.rs"]
mod control_test;
