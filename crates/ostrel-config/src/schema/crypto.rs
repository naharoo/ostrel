use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};

use crate::secret::{SecretKeys, deserialize_checked};
use crate::{SecretRef, SecretReferenceError};

/// `crypto`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CryptoConfig {
    pub payload_encryption: PayloadEncryptionConfig,
}

/// `crypto.payload_encryption`. Which provider section must be present is checked by structural validation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PayloadEncryptionConfig {
    pub provider: KeyProviderKind,
    #[serde(rename = "static")]
    pub static_keys: Option<StaticKeysConfig>,
    pub aws_kms: Option<AwsKmsConfig>,
    pub dek_rotation: DekRotationConfig,
    pub dek_cache: DekCacheConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyProviderKind {
    #[default]
    None,
    Static,
    AwsKms,
}

/// `crypto.payload_encryption.static`: master keys of the static `KeyProvider`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticKeysConfig {
    pub keys: SecretRef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StaticKeysKeys {
    #[serde(default)]
    keys: Option<IgnoredAny>,
    #[serde(default)]
    keys_env: Option<String>,
    #[serde(default)]
    keys_file: Option<PathBuf>,
}

impl TryFrom<StaticKeysKeys> for StaticKeysConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: StaticKeysKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            keys: SecretKeys::new(keys.keys, keys.keys_env, keys.keys_file).required("keys")?,
        })
    }
}

/// `crypto.payload_encryption.aws_kms`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwsKmsConfig {
    /// Key ARN or alias.
    pub key_id: String,
    /// Absent means the AWS default region chain.
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub dek_scope: DekScope,
    /// Tenant to KMS key id, for per-tenant master keys.
    #[serde(default)]
    pub tenant_keys: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DekScope {
    Cluster,
    Tenant,
    #[default]
    TenantOp,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DekRotationConfig {
    #[serde(with = "humantime_serde")]
    pub max_age: Duration,
    pub max_uses: u64,
}

impl Default for DekRotationConfig {
    fn default() -> Self {
        Self {
            max_age: Duration::from_hours(1),
            max_uses: 1 << 24,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DekCacheConfig {
    pub max_entries: u32,
    #[serde(with = "humantime_serde")]
    pub ttl: Duration,
}

impl Default for DekCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            ttl: Duration::from_mins(5),
        }
    }
}

impl<'de> Deserialize<'de> for StaticKeysConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, StaticKeysKeys, Self>(deserializer)
    }
}

#[cfg(test)]
#[path = "crypto_test.rs"]
mod crypto_test;
