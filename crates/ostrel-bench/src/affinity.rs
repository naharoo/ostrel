//! Limiting a process to some CPUs and reading from the running process what it may use.

use crate::cpu_plan::CpuListError;

/// Why a limit could not be applied or confirmed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AffinityError {
    #[error("the limit of process {pid} is not confirmed: it has no thread to read")]
    NoThreads { pid: u32 },
    #[error("the limit of process {pid} is not confirmed: thread {thread} may run on {found}, not on {expected}")]
    NotConfirmed {
        pid: u32,
        thread: u32,
        found: String,
        expected: String,
    },
    #[error("process {pid} could not be limited to CPUs {cpus}: {reason}")]
    Pin {
        pid: u32,
        cpus: String,
        reason: String,
    },
    #[error("the CPUs of process {pid} could not be read: {reason}")]
    Unreadable { pid: u32, reason: String },
}

/// Why the status of a thread does not say which CPUs it may use.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StatusError {
    #[error("the status has no Cpus_allowed_list line")]
    NoAllowedLine,
    #[error("the Cpus_allowed_list of the status is not a list: {0}")]
    NotAList(CpuListError),
}

/// The CPUs the status text of a thread says it may use.
pub fn allowed_of_status(_status: &str) -> Result<Vec<usize>, StatusError> {
    Err(StatusError::NoAllowedLine)
}

/// Whether every thread of `pid` may use exactly `expected`.
pub fn check_confirmed(
    _pid: u32,
    _expected: &[usize],
    _threads: &[(u32, Vec<usize>)],
) -> Result<(), AffinityError> {
    Ok(())
}

/// Limits every thread of `pid` to `cpus`.
pub fn pin(_pid: u32, _cpus: &[usize]) -> Result<(), AffinityError> {
    Ok(())
}

/// What each thread of `pid` (its id and its CPUs) may use now, as the process itself reports.
pub fn allowed(_pid: u32) -> Result<Vec<(u32, Vec<usize>)>, AffinityError> {
    Ok(Vec::new())
}

/// Reads back the limit of the running process `pid` and checks it is `expected` on every thread.
pub fn confirm(pid: u32, expected: &[usize]) -> Result<(), AffinityError> {
    check_confirmed(pid, expected, &allowed(pid)?)
}

#[cfg(test)]
#[path = "affinity_test.rs"]
mod affinity_test;
