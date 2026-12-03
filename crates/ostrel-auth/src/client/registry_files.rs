use std::io;
use std::path::{Path, PathBuf};

/// Why the files of an `auth.client.clients_files` pattern cannot be listed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryFilesError {
    #[error("`{pattern}` is not a valid glob pattern at character {position}: {reason}")]
    InvalidPattern {
        pattern: String,
        position: usize,
        reason: &'static str,
    },
    #[error("cannot list `{}` while expanding `{pattern}`", path.display())]
    Unlistable {
        pattern: String,
        path: PathBuf,
        kind: io::ErrorKind,
    },
}

/// The regular files a `clients_files` glob pattern matches, in path order.
pub fn expand_clients_files(pattern: &str) -> Result<Vec<PathBuf>, RegistryFilesError> {
    let matches = glob::glob(pattern).map_err(|error| RegistryFilesError::InvalidPattern {
        pattern: pattern.to_owned(),
        position: error.pos,
        reason: error.msg,
    })?;
    let mut files = Vec::new();
    for entry in matches {
        let path = entry.map_err(|error| unlistable(pattern, &error))?;
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn unlistable(pattern: &str, error: &glob::GlobError) -> RegistryFilesError {
    RegistryFilesError::Unlistable {
        pattern: pattern.to_owned(),
        path: error.path().to_path_buf(),
        kind: error.error().kind(),
    }
}

pub fn read_clients_file(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path)
}

#[cfg(test)]
#[path = "registry_files_test.rs"]
mod registry_files_test;
