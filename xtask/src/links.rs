//! The check that every intra-repository link of the Markdown files resolves.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// A link as written in a Markdown file: the 1-based line it is on and its target, verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) line: usize,
    pub(crate) target: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    MissingFile,
    EscapesRepository,
    MissingAnchor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) file: PathBuf,
    pub(crate) line: usize,
    pub(crate) target: String,
    pub(crate) problem: Problem,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) files: usize,
    pub(crate) links: usize,
    pub(crate) violations: Vec<Violation>,
}

impl Report {
    pub(crate) fn is_ok(&self) -> bool {
        self.violations.is_empty()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.files, self.links)
    }
}

/// The GitHub anchor of a heading's text.
pub(crate) fn slug(_heading: &str) -> String {
    String::new()
}

/// The anchors of the headings of a Markdown text, in order, repeated ones suffixed as GitHub does.
pub(crate) fn headings(_markdown: &str) -> Vec<String> {
    Vec::new()
}

/// Every link of a Markdown text that is to be resolved.
pub(crate) fn links(_markdown: &str) -> Vec<Link> {
    Vec::new()
}

/// Resolves every link of `docs`, keyed by repository-relative path; `exists` answers for the files that are not
/// Markdown.
pub(crate) fn check(_docs: &BTreeMap<PathBuf, String>, _exists: impl Fn(&Path) -> bool) -> Report {
    Report::default()
}

/// Every Markdown file under `root` that the repository tracks, keyed by its path relative to `root`.
pub(crate) fn collect(_root: &Path) -> io::Result<BTreeMap<PathBuf, String>> {
    Ok(BTreeMap::new())
}

#[cfg(test)]
#[path = "links_test.rs"]
mod links_test;
