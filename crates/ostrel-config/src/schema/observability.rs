use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::secret::{SecretKeys, deserialize_checked, serialize_optional_secret};
use crate::{SecretRef, SecretReferenceError};

/// `observability`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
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

config_enum! {
    #[derive(Default)]
    pub enum OtlpProtocol {
        #[default]
        Grpc = "grpc",
        Http = "http",
    }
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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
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

impl Serialize for OtlpConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            endpoint,
            protocol,
            headers,
            sample_ratio,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("endpoint", endpoint)?;
        map.serialize_entry("protocol", protocol)?;
        serialize_optional_secret(&mut map, "headers", headers.as_ref())?;
        map.serialize_entry("sample_ratio", sample_ratio)?;
        map.end()
    }
}

#[cfg(test)]
#[path = "observability_test.rs"]
mod observability_test;
