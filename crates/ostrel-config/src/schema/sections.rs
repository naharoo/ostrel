//! Small top-level sections that each hold a handful of plain settings.

use ostrel_gateway_proto::identifiers::GroupName;
use serde::{Deserialize, Serialize};

use crate::{ByteSize, CelExpression, ConfigDuration, OpGlob};

/// `responders`: Registration leases and limits.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RespondersConfig {
    pub lease_ttl: ConfigDuration,
    pub heartbeat_interval: ConfigDuration,
    pub max_registrations_per_session: u32,
}

impl Default for RespondersConfig {
    fn default() -> Self {
        Self {
            lease_ttl: ConfigDuration::from_secs(30),
            heartbeat_interval: ConfigDuration::from_secs(10),
            max_registrations_per_session: 64,
        }
    }
}

/// `groups`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct GroupsConfig {
    pub overrides: Vec<GroupOverride>,
}

/// A per-Group `group_max_in_flight` for the ops matching `ops`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GroupOverride {
    pub ops: Vec<OpGlob>,
    #[serde(
        deserialize_with = "crate::parsed::value",
        serialize_with = "crate::parsed::serialize_value"
    )]
    pub group: GroupName,
    pub group_max_in_flight: u32,
}

/// `tenancy`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TenancyConfig {
    /// CEL string expression over `client` and `user`.
    pub tenant: CelExpression,
}

impl Default for TenancyConfig {
    fn default() -> Self {
        Self {
            tenant: CelExpression::new(
                "has(user.tenant) ? user.tenant : (\"tenant\" in client.labels ? client.labels[\"tenant\"] : \"\")",
            ),
        }
    }
}

/// `metadata`: custom Caller-to-Responder metadata.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetadataConfig {
    pub allowed_prefixes: Vec<String>,
    pub max_entries: u32,
    pub max_total_bytes: ByteSize,
}

impl Default for MetadataConfig {
    fn default() -> Self {
        Self {
            allowed_prefixes: vec!["x-ostrel-meta-".to_owned()],
            max_entries: 32,
            max_total_bytes: ByteSize::from_kib(8),
        }
    }
}

/// `registry`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RegistryConfig {
    pub retained_revisions: u32,
    pub ownership: Vec<OwnershipRule>,
}

impl Default for RegistryConfig {
    fn default() -> Self {
        Self {
            retained_revisions: 20,
            ownership: Vec::new(),
        }
    }
}

/// Who may push Contracts whose package starts with `prefix`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipRule {
    pub prefix: String,
    /// CEL bool expression over `control` and `now`.
    pub allow: CelExpression,
}

/// One entry of `quotas`. Which fields a kind needs is checked by structural validation.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaConfig {
    pub name: String,
    pub ops: Vec<OpGlob>,
    pub kind: QuotaKind,
    /// CEL string expression; `""` at call time means the quota does not apply.
    pub key: CelExpression,
    #[serde(default)]
    pub rate_per_second: Option<f64>,
    #[serde(default)]
    pub burst: Option<u32>,
    #[serde(default)]
    pub max_in_flight: Option<u32>,
    #[serde(default)]
    pub mode: QuotaMode,
}

config_enum! {
    pub enum QuotaKind {
        Rate = "rate",
        Concurrency = "concurrency",
    }
}

config_enum! {
    #[derive(Default)]
    pub enum QuotaMode {
        #[default]
        Exact = "exact",
        Local = "local",
    }
}

/// `audit`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuditConfig {
    pub store_in_backend: bool,
    pub retention: ConfigDuration,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            store_in_backend: true,
            retention: ConfigDuration::from_hours(168),
        }
    }
}

/// `sdk`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SdkConfig {
    pub supported_minor_window: u32,
}

impl Default for SdkConfig {
    fn default() -> Self {
        Self {
            supported_minor_window: 4,
        }
    }
}

#[cfg(test)]
#[path = "sections_test.rs"]
mod sections_test;
