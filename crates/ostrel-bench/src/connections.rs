//! The pure parts of the connections benchmark: the steps, the facts read from a node's process, what bounded
//! the count and the summary of the runs.

use crate::samples::SummaryError;

/// Why a fact of a process could not be read from what the machine reports.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FactsError {
    #[error("the status has no VmRSS line")]
    NoResidentLine,
    #[error("the VmRSS line `{0}` is not a number of kB")]
    BadResidentLine(String),
    #[error("the limits have no `Max open files` line")]
    NoOpenFilesLine,
    #[error("the `Max open files` line `{0}` has no soft and hard limit")]
    BadOpenFilesLine(String),
}

/// The open files a process may have: a limit of `None` is unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenFiles {
    pub soft: Option<u64>,
    pub hard: Option<u64>,
}

/// What bounded the connections a node held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    HarnessFileDescriptors,
    MachineFileTable,
    HarnessPorts,
    NodeFileDescriptors { open: u64, limit: u64 },
    Node(String),
}

/// What one run held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub asked: usize,
    pub held: usize,
    pub resident_bytes: u64,
    pub bound: Option<Bound>,
}

/// Several runs of the connections benchmark, in words.
pub fn summary_line(_runs: &[Held]) -> Result<String, SummaryError> {
    Ok(String::new())
}

/// The counts to open connections up to, one step after the other, ending at `asked`.
pub fn steps(_asked: usize) -> Vec<usize> {
    Vec::new()
}

/// The resident memory in bytes the status text of a process reports.
pub fn resident_bytes_of_status(_status: &str) -> Result<u64, FactsError> {
    Err(FactsError::NoResidentLine)
}

/// The limit of open files the limits text of a process reports.
pub fn open_files_of_limits(_limits: &str) -> Result<OpenFiles, FactsError> {
    Err(FactsError::NoOpenFilesLine)
}

/// What bounded the count, from the operating system's error of the failed connection (if it gave one), the text
/// of the refusal, and the node's open files and soft limit.
pub fn classify(
    _os_error: Option<i32>,
    _refusal: &str,
    _node_open: u64,
    _node_limit: Option<u64>,
) -> Bound {
    Bound::Node(String::new())
}

impl std::fmt::Display for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("")
    }
}

#[cfg(test)]
#[path = "connections_test.rs"]
mod connections_test;
