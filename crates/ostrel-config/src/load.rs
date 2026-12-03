use std::path::{Path, PathBuf};

use crate::{ClusterConfig, ConfigViolations, ParseError};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("cannot read config file `{}`", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config file `{}`: {source}", path.display())]
    Invalid { path: PathBuf, source: ParseError },
    #[error("config file `{}` breaks structural rules: {violations}", path.display())]
    Violations {
        path: PathBuf,
        violations: ConfigViolations,
    },
}

impl PartialEq for LoadError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Read { path: a, source: x }, Self::Read { path: b, source: y }) => {
                a == b && x.kind() == y.kind()
            }
            (Self::Invalid { path: a, source: x }, Self::Invalid { path: b, source: y }) => {
                a == b && x == y
            }
            (
                Self::Violations {
                    path: a,
                    violations: x,
                },
                Self::Violations {
                    path: b,
                    violations: y,
                },
            ) => a == b && x == y,
            (Self::Read { .. } | Self::Invalid { .. } | Self::Violations { .. }, _) => false,
        }
    }
}

/// Reads, parses and structurally validates the cluster config file. CEL expressions are not compiled
/// and secret references are not resolved.
pub fn load_cluster_config(path: &Path) -> Result<ClusterConfig, LoadError> {
    let yaml = std::fs::read_to_string(path).map_err(|source| LoadError::Read {
        path: path.to_owned(),
        source,
    })?;
    let config = ClusterConfig::from_yaml(&yaml).map_err(|source| LoadError::Invalid {
        path: path.to_owned(),
        source,
    })?;
    config
        .validate()
        .map_err(|violations| LoadError::Violations {
            path: path.to_owned(),
            violations,
        })?;
    Ok(config)
}

#[cfg(test)]
#[path = "load_test.rs"]
mod load_test;
