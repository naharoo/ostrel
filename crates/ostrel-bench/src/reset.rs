//! The reset of the Backend before each benchmark of the remote rig: a command the environment provides, run and
//! waited for, then every node waited for until it answers ready.

pub trait ResetRunner {
    /// Runs the reset command to its end: its exit code, none where a signal ended it.
    fn run(&self) -> impl Future<Output = Result<Option<i32>, String>>;
}

pub trait Readiness {
    fn until_ready(&self, node: &str) -> impl Future<Output = Result<(), NotReady>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotReady;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResetError {
    #[error("the reset command could not be started: {0}")]
    NotStarted(String),
    #[error("the reset command exited with status {}", .0.map_or_else(|| "none".to_owned(), |code| code.to_string()))]
    Failed(Option<i32>),
    #[error("node {0} did not become ready after the reset")]
    NotReady(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum CadenceError<E> {
    Reset(ResetError),
    Run { run: usize, error: E },
}

pub async fn reset<R: ResetRunner, N: Readiness>(
    _runner: &R,
    _readiness: &N,
    _nodes: &[String],
) -> Result<(), ResetError> {
    Ok(())
}

/// The runs of one benchmark, after one reset.
pub async fn benchmark_runs<R: ResetRunner, N: Readiness, T, E>(
    _runner: &R,
    _readiness: &N,
    _nodes: &[String],
    _runs: usize,
    _measure: impl AsyncFnMut(usize) -> Result<T, E>,
) -> Result<Vec<T>, CadenceError<E>> {
    Ok(Vec::new())
}

#[cfg(test)]
#[path = "reset_test.rs"]
mod reset_test;
