//! The secret references of a cluster config, read from the environment and the files they name.

use ostrel_config::{ClusterConfig, SecretResolutionError, SecretSource};

/// A secret reference the node could not read, at the config key that set it.
#[derive(Debug, thiserror::Error)]
#[error("{key}: {source}")]
pub struct SecretProblem {
    pub key: String,
    #[source]
    pub source: SecretResolutionError,
}

impl PartialEq for SecretProblem {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.source == other.source
    }
}

/// Reads every secret reference of the config and reports each one that could not be read. The values are
/// dropped again: this answers whether the references resolve, not what they hold.
pub fn unreadable_secrets(config: &ClusterConfig, source: &SecretSource<'_>) -> Vec<SecretProblem> {
    config
        .secret_references()
        .into_iter()
        .filter_map(|named| {
            named
                .reference
                .resolve(source)
                .err()
                .map(|error| SecretProblem {
                    key: named.key,
                    source: error,
                })
        })
        .collect()
}

#[cfg(test)]
#[path = "secrets_test.rs"]
mod secrets_test;
