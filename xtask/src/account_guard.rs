//! The check that no tracked file identifies an AWS account.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Where the scanned file list came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Git,
    Tree { why: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForbiddenFile {
    Tfvars,
    Tfstate,
    ProviderLock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Finding {
    AccountNumber { line: usize },
    Arn { line: usize },
    AccessKeyId { line: usize },
    ForbiddenFile(ForbiddenFile),
    IgnoreEntryMissing(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) file: PathBuf,
    pub(crate) finding: Finding,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) files: usize,
    pub(crate) source: Option<Source>,
    pub(crate) violations: Vec<Violation>,
}

impl Report {
    pub(crate) fn is_ok(&self) -> bool {
        self.violations.is_empty()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.files)
    }
}

#[derive(Debug)]
pub(crate) struct Scanned {
    pub(crate) files: BTreeMap<PathBuf, String>,
    pub(crate) source: Source,
}

pub(crate) fn check(_files: &BTreeMap<PathBuf, String>) -> Report {
    Report::default()
}

pub(crate) fn collect(
    _root: &Path,
    _ls_files: impl FnOnce(&Path) -> io::Result<Vec<u8>>,
    _require_git: bool,
) -> io::Result<Scanned> {
    Ok(Scanned {
        files: BTreeMap::new(),
        source: Source::Git,
    })
}

#[cfg(test)]
#[path = "account_guard_test.rs"]
mod account_guard_test;
