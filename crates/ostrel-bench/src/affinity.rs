//! Limiting a process to some CPUs and reading from the running process what it may use.

use std::path::Path;
use std::process::Command;

use crate::cpu_plan::{CpuListError, format_cpu_list, parse_cpu_list};

/// Why a limit could not be applied or confirmed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AffinityError {
    #[error("the limit of process {pid} is not confirmed: it has no thread to read")]
    NoThreads { pid: u32 },
    #[error(
        "the limit of process {pid} is not confirmed: thread {thread} may run on {found}, not on {expected}"
    )]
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
pub fn allowed_of_status(status: &str) -> Result<Vec<usize>, StatusError> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
        .ok_or(StatusError::NoAllowedLine)?;
    parse_cpu_list(line).map_err(StatusError::NotAList)
}

/// Whether every thread of `pid` may use exactly `expected`.
pub fn check_confirmed(
    pid: u32,
    expected: &[usize],
    threads: &[(u32, Vec<usize>)],
) -> Result<(), AffinityError> {
    if threads.is_empty() {
        return Err(AffinityError::NoThreads { pid });
    }
    match threads.iter().find(|(_, cpus)| cpus != expected) {
        None => Ok(()),
        Some((thread, found)) => Err(AffinityError::NotConfirmed {
            pid,
            thread: *thread,
            found: format_cpu_list(found),
            expected: format_cpu_list(expected),
        }),
    }
}

/// The `taskset` that limits every thread of `pid` to `list`, which says what it has to say in the C locale.
pub fn taskset_command(pid: u32, list: &str) -> Command {
    let mut command = Command::new("taskset");
    command
        .args(["-a", "-p", "-c", list, &pid.to_string()])
        .env("LC_ALL", "C");
    command
}

/// Limits every thread of `pid` to `cpus`, as `taskset -a` does.
pub fn pin(pid: u32, cpus: &[usize]) -> Result<(), AffinityError> {
    let list = format_cpu_list(cpus);
    let refused = |reason: String| AffinityError::Pin {
        pid,
        cpus: list.clone(),
        reason,
    };
    let output = taskset_command(pid, &list)
        .output()
        .map_err(|error| refused(format!("taskset did not run: {error}")))?;
    if output.status.success() {
        return Ok(());
    }
    Err(refused(
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    ))
}

/// What each thread of `pid` (its id and its CPUs) may use now, as the process itself reports, in thread order.
pub fn allowed(pid: u32) -> Result<Vec<(u32, Vec<usize>)>, AffinityError> {
    allowed_in(Path::new("/proc"), pid)
}

/// What each thread of `pid` may use, read from the proc filesystem mounted at `proc`.
pub fn allowed_in(proc: &Path, pid: u32) -> Result<Vec<(u32, Vec<usize>)>, AffinityError> {
    let tasks = format!("{}/{pid}/task", proc.display());
    let unreadable = |what: &str, error: &dyn std::fmt::Display| AffinityError::Unreadable {
        pid,
        reason: format!("{error} {what}"),
    };
    let mut threads = Vec::new();
    for entry in std::fs::read_dir(&tasks)
        .map_err(|error| unreadable(&format!("reading {tasks}"), &error))?
    {
        let entry = entry.map_err(|error| unreadable(&format!("reading {tasks}"), &error))?;
        let Ok(thread) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let path = entry.path().join("status");
        let status = match std::fs::read_to_string(&path) {
            Ok(status) => status,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(unreadable(&format!("reading {}", path.display()), &error));
            }
        };
        let cpus = allowed_of_status(&status).map_err(|error| AffinityError::Unreadable {
            pid,
            reason: error.to_string(),
        })?;
        threads.push((thread, cpus));
    }
    threads.sort_unstable();
    Ok(threads)
}

/// Reads back the limit of the running process `pid` and checks it is `expected` on every thread.
pub fn confirm(pid: u32, expected: &[usize]) -> Result<(), AffinityError> {
    check_confirmed(pid, expected, &allowed(pid)?)
}

#[cfg(test)]
#[path = "affinity_test.rs"]
mod affinity_test;
