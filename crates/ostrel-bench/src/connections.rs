//! The pure parts of the connections benchmark: the steps, the facts read from a node's process, what bounded
//! the count and the summary of the runs.

use crate::samples::{SummaryError, spread_of_counts};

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
pub fn summary_line(runs: &[Held]) -> Result<String, SummaryError> {
    let first = runs.first().ok_or(SummaryError::NoSamples)?;
    let held = spread_of_counts(&runs.iter().map(|run| run.held as u64).collect::<Vec<_>>())?;
    let resident = spread_of_counts(
        &runs
            .iter()
            .map(|run| run.resident_bytes)
            .collect::<Vec<_>>(),
    )?;
    let mut bounds: Vec<String> = Vec::new();
    for bound in runs.iter().filter_map(|run| run.bound.as_ref()) {
        let text = bound.to_string();
        if !bounds.contains(&text) {
            bounds.push(text);
        }
    }
    let stopped = if bounds.is_empty() {
        "nothing, every run held the count asked".to_owned()
    } else {
        bounds.join("; ")
    };
    Ok(format!(
        "connections: asked {}, held {} [{}-{}] over {} runs, node resident {:.1} MiB [{:.1}-{:.1}] at that count; stopped by: {stopped}",
        first.asked,
        held.median,
        held.min,
        held.max,
        runs.len(),
        mebibytes(resident.median),
        mebibytes(resident.min),
        mebibytes(resident.max),
    ))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a resident size far below 2^52 bytes is exact as a float"
)]
fn mebibytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// The connections opened between two looks at the node.
const STEP: usize = 1_000;

/// How close to its file limit a node counts as at it: its own listeners, the Backend connection and the logs
/// hold files besides the connections.
const NODE_FILE_SLACK: u64 = 16;

/// The counts to open connections up to, one step after the other, ending at `asked`.
pub fn steps(asked: usize) -> Vec<usize> {
    (1..=asked.div_ceil(STEP))
        .map(|step| (step * STEP).min(asked))
        .collect()
}

/// The resident memory in bytes the status text of a process reports.
pub fn resident_bytes_of_status(status: &str) -> Result<u64, FactsError> {
    let rest = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .ok_or(FactsError::NoResidentLine)?
        .trim();
    let kilobytes = rest
        .strip_suffix(" kB")
        .and_then(|number| number.trim().parse::<u64>().ok())
        .ok_or_else(|| FactsError::BadResidentLine(rest.to_owned()))?;
    Ok(kilobytes * 1024)
}

/// The limit of open files the limits text of a process reports.
pub fn open_files_of_limits(limits: &str) -> Result<OpenFiles, FactsError> {
    let (line, rest) = limits
        .lines()
        .find_map(|line| Some((line, line.strip_prefix("Max open files")?)))
        .ok_or(FactsError::NoOpenFilesLine)?;
    let bad = || FactsError::BadOpenFilesLine(line.trim_end().to_owned());
    let mut numbers = rest.split_whitespace();
    let mut limit = || -> Result<Option<u64>, FactsError> {
        match numbers.next().ok_or_else(bad)? {
            "unlimited" => Ok(None),
            number => number
                .parse::<u64>()
                .map(Some)
                .map_err(|_not_a_number| bad()),
        }
    };
    Ok(OpenFiles {
        soft: limit()?,
        hard: limit()?,
    })
}

/// What bounded the count, from the operating system's error of the failed connection (if it gave one), the text
/// of the refusal, and the node's open files and soft limit.
pub fn classify(
    os_error: Option<i32>,
    refusal: &str,
    node_open: u64,
    node_limit: Option<u64>,
) -> Bound {
    match (os_error, node_limit) {
        (Some(EMFILE), _) => Bound::HarnessFileDescriptors,
        (Some(ENFILE), _) => Bound::MachineFileTable,
        (Some(EADDRNOTAVAIL), _) => Bound::HarnessPorts,
        (_, Some(limit)) if node_open + NODE_FILE_SLACK >= limit => Bound::NodeFileDescriptors {
            open: node_open,
            limit,
        },
        _else => Bound::Node(refusal.to_owned()),
    }
}

const ENFILE: i32 = 23;
const EMFILE: i32 = 24;
const EADDRNOTAVAIL: i32 = 99;

impl std::fmt::Display for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HarnessFileDescriptors => f.write_str(
                "the harness ran out of file descriptors: a limit of the harness process, not of the node",
            ),
            Self::MachineFileTable => f.write_str(
                "the machine's table of open files is full: a limit of the machine, not of the node",
            ),
            Self::HarnessPorts => f.write_str(
                "the harness ran out of local ports to connect from: a limit of the machine, not of the node",
            ),
            Self::NodeFileDescriptors { open, limit } => write!(
                f,
                "the node holds {open} of the {limit} files its process may open: a limit set on the process, not a refusal of the node"
            ),
            Self::Node(text) => write!(f, "the node refused: {text}"),
        }
    }
}

#[cfg(test)]
#[path = "connections_test.rs"]
mod connections_test;
