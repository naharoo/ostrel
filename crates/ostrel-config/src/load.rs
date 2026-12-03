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
