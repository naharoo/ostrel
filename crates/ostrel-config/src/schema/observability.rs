use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};

use crate::secret::{SecretKeys, deserialize_checked};
use crate::{SecretRef, SecretReferenceError};

/// `observability`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ObservabilityConfig {
    /// Absent means no OTLP export.
    pub otlp: Option<OtlpConfig>,
    pub metrics: MetricsConfig,
    pub logs: LogsConfig,
    /// User Attributes copied to spans (opt-in, may be PII).
    pub trace_user_attributes: Vec<String>,
    /// User Attributes copied to log lines (opt-in, may be PII).
    pub log_user_attributes: Vec<String>,
}

/// `observability.otlp`.
#[derive(Debug, Clone, PartialEq)]
pub struct OtlpConfig {
    pub endpoint: String,
    pub protocol: OtlpProtocol,
    pub headers: Option<SecretRef>,
    /// Parent-based trace sampling ratio.
    pub sample_ratio: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OtlpProtocol {
    #[default]
    Grpc,
    Http,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OtlpKeys {
    endpoint: String,
    #[serde(default)]
    protocol: OtlpProtocol,
    #[serde(default)]
    headers: Option<IgnoredAny>,
    #[serde(default)]
    headers_env: Option<String>,
    #[serde(default)]
    headers_file: Option<PathBuf>,
    #[serde(default = "full_sampling")]
    sample_ratio: f64,
}

const fn full_sampling() -> f64 {
    1.0
}

impl TryFrom<OtlpKeys> for OtlpConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: OtlpKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            endpoint: keys.endpoint,
            protocol: keys.protocol,
            headers: SecretKeys::new(keys.headers, keys.headers_env, keys.headers_file)
                .optional("headers")?,
            sample_ratio: keys.sample_ratio,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetricsConfig {
    pub exemplars: bool,
    pub group_label: bool,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            exemplars: false,
            group_label: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogsConfig {
    pub include_tenant: bool,
}

impl Default for LogsConfig {
    fn default() -> Self {
        Self {
            include_tenant: true,
        }
    }
}

impl<'de> Deserialize<'de> for OtlpConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, OtlpKeys, Self>(deserializer)
    }
}

#[cfg(test)]
#[path = "observability_test.rs"]
mod observability_test;
