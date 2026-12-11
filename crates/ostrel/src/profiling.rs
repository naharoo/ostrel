//! The in-process profile of a node, written when it shuts down.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const OUTPUT_VAR: &str = "OSTREL_PROFILE_OUTPUT";

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error("not built")]
    NotBuilt { path: PathBuf },
    #[error("empty")]
    Empty,
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("write")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

pub struct Stack {
    pub thread: String,
    pub frames: Vec<String>,
    pub samples: u64,
}

pub fn request(_value: Option<OsString>, _built: bool) -> Result<Option<PathBuf>, RequestError> {
    Ok(None)
}

pub fn folded(_stacks: Vec<Stack>) -> String {
    String::new()
}

pub fn write(_path: &Path, _text: &str) -> Result<(), ProfileError> {
    Ok(())
}

#[cfg(feature = "profiling")]
pub struct Profiler;

#[cfg(feature = "profiling")]
impl Profiler {
    pub fn start(_path: PathBuf) -> Result<Self, ProfileError> {
        Ok(Self)
    }

    pub fn folded(&self) -> String {
        String::new()
    }

    pub fn finish(self) -> Result<(), ProfileError> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "profiling_test.rs"]
mod profiling_test;
