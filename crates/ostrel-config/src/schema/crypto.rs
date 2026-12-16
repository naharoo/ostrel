use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::secret::{SecretKeys, deserialize_checked, serialize_secret};
use crate::{ConfigDuration, SecretRef, SecretReferenceError};

/// `crypto`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CryptoConfig {
    pub payload_encryption: PayloadEncryptionConfig,
}

/// `crypto.payload_encryption`. Which provider section must be present is checked by structural validation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PayloadEncryptionConfig {
    pub provider: KeyProviderKind,
    #[serde(rename = "static")]
    pub static_keys: Option<StaticKeysConfig>,
    pub aws_kms: Option<AwsKmsConfig>,
    pub dek_rotation: DekRotationConfig,
    pub dek_cache: DekCacheConfig,
}

config_enum! {
    #[derive(Default)]
    pub enum KeyProviderKind {
        #[default]
        None = "none",
        Static = "static",
        AwsKms = "aws-kms",
    }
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
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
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

config_enum! {
    #[derive(Default)]
    pub enum DekScope {
        Cluster = "cluster",
        Tenant = "tenant",
        #[default]
        TenantOp = "tenant_op",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DekRotationConfig {
    pub max_age: ConfigDuration,
    pub max_uses: u64,
}

impl Default for DekRotationConfig {
    fn default() -> Self {
        Self {
            max_age: ConfigDuration::from_hours(1),
            max_uses: 1 << 24,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DekCacheConfig {
    pub max_entries: u32,
    pub ttl: ConfigDuration,
}

impl Default for DekCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            ttl: ConfigDuration::from_mins(5),
        }
    }
}

impl<'de> Deserialize<'de> for StaticKeysConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, StaticKeysKeys, Self>(deserializer)
    }
}

impl Serialize for StaticKeysConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self { keys } = self;
        let mut map = serializer.serialize_map(None)?;
        serialize_secret(&mut map, "keys", keys)?;
        map.end()
    }
}

#[cfg(test)]
#[path = "crypto_test.rs"]
mod crypto_test;
