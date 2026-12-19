//! The custom metadata of a call: what the caller may send to responders.

use std::collections::BTreeMap;
use std::fmt;

use ostrel_config::{ByteSize, MetadataConfig};
use ostrel_gateway_proto::reserved_metadata::is_reserved;
use ostrel_proto::ostrel::internal::v1::CallMetadata;

/// A metadata entry Ostrel refuses to forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetadataViolation {
    TooManyEntries { count: u32, max: u32 },
    EmptyKey,
    KeyNotLowercase { key: String },
    ReservedKey { key: String },
    KeyNotAllowed { key: String },
    TooLarge { bytes: u64, max: ByteSize },
}

impl fmt::Display for MetadataViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyEntries { count, max } => {
                write!(
                    f,
                    "metadata has {count} entries, more than the {max} allowed"
                )
            }
            Self::EmptyKey => f.write_str("a metadata key is empty"),
            Self::KeyNotLowercase { key } => write!(f, "metadata key `{key}` is not lowercase"),
            Self::ReservedKey { key } => write!(f, "metadata key `{key}` is reserved by Ostrel"),
            Self::KeyNotAllowed { key } => {
                write!(
                    f,
                    "metadata key `{key}` does not start with an allowed prefix"
                )
            }
            Self::TooLarge { bytes, max } => {
                write!(
                    f,
                    "metadata is {bytes} bytes, over the limit of {} bytes",
                    max.bytes()
                )
            }
        }
    }
}

/// The metadata of a call, as the responders receive it.
pub fn validate_metadata(
    entries: &BTreeMap<String, String>,
    config: &MetadataConfig,
) -> Result<CallMetadata, MetadataViolation> {
    // More entries than a u32 counts are more than any configured maximum, so a saturated count refuses the
    // call just the same; only the count the refusal names would be imprecise.
    let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
    if count > config.max_entries {
        return Err(MetadataViolation::TooManyEntries {
            count,
            max: config.max_entries,
        });
    }
    let mut bytes = 0_u64;
    for (key, value) in entries {
        if key.is_empty() {
            return Err(MetadataViolation::EmptyKey);
        }
        if key.chars().any(char::is_uppercase) {
            return Err(MetadataViolation::KeyNotLowercase { key: key.clone() });
        }
        if is_reserved(key) {
            return Err(MetadataViolation::ReservedKey { key: key.clone() });
        }
        if !config
            .allowed_prefixes
            .iter()
            .any(|prefix| key.starts_with(prefix.as_str()))
        {
            return Err(MetadataViolation::KeyNotAllowed { key: key.clone() });
        }
        bytes = bytes
            .saturating_add(key.len() as u64)
            .saturating_add(value.len() as u64);
    }
    if bytes > config.max_total_bytes.bytes() {
        return Err(MetadataViolation::TooLarge {
            bytes,
            max: config.max_total_bytes,
        });
    }
    Ok(CallMetadata {
        entries: entries
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    })
}

#[cfg(test)]
#[path = "custom_metadata_test.rs"]
mod custom_metadata_test;
