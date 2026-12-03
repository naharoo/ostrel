use std::path::{Path, PathBuf};

use crate::{ClusterConfig, ParseError};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("cannot read config file `{}`", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config file `{}`: {source}", path.display())]
    Invalid { path: PathBuf, source: ParseError },
}

/// Reads and parses the cluster config file. Secret references are not resolved.
pub fn load_cluster_config(path: &Path) -> Result<ClusterConfig, LoadError> {
    let yaml = std::fs::read_to_string(path).map_err(|source| LoadError::Read {
        path: path.to_owned(),
        source,
    })?;
    ClusterConfig::from_yaml(&yaml).map_err(|source| LoadError::Invalid {
        path: path.to_owned(),
        source,
    })
}
