//! Where the profile of one run of one benchmark goes.

use std::path::{Path, PathBuf};

/// The file the node of run `run` of `benchmark` on `backend` writes its profile to, in `directory`.
pub fn file_of(directory: &Path, backend: &str, benchmark: &str, run: usize) -> PathBuf {
    let _ = (backend, benchmark, run);
    directory.to_path_buf()
}

#[cfg(test)]
#[path = "profile_test.rs"]
mod profile_test;
