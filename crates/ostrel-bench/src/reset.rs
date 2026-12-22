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
    #[error("{}", exit_text(*.0))]
    Failed(Option<i32>),
    #[error("node {0} did not become ready after the reset")]
    NotReady(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum CadenceError<E> {
    Reset(ResetError),
    Run { run: usize, error: E },
}

fn exit_text(code: Option<i32>) -> String {
    match code {
        Some(code) => format!("the reset command exited with status {code}"),
        None => "the reset command was ended by a signal".to_owned(),
    }
}

/// Runs the reset command, which a non-zero exit fails with its status, then waits for each node in turn: the
/// first that does not become ready fails the reset by name, and the nodes after it are not asked.
pub async fn reset<R: ResetRunner, N: Readiness>(
    runner: &R,
    readiness: &N,
    nodes: &[String],
) -> Result<(), ResetError> {
    match runner.run().await.map_err(ResetError::NotStarted)? {
        Some(0) => {}
        other => return Err(ResetError::Failed(other)),
    }
    for node in nodes {
        readiness
            .until_ready(node)
            .await
            .map_err(|NotReady| ResetError::NotReady(node.clone()))?;
    }
    Ok(())
}

/// The runs of one benchmark, after one reset and not one before each run: the runs of a benchmark share the
/// cluster the reset left. A run that fails ends the benchmark, naming the run.
pub async fn benchmark_runs<R: ResetRunner, N: Readiness, T, E>(
    runner: &R,
    readiness: &N,
    nodes: &[String],
    runs: usize,
    mut measure: impl AsyncFnMut(usize) -> Result<T, E>,
) -> Result<Vec<T>, CadenceError<E>> {
    reset(runner, readiness, nodes)
        .await
        .map_err(CadenceError::Reset)?;
    let mut measured = Vec::with_capacity(runs);
    for run in 1..=runs {
        measured.push(
            measure(run)
                .await
                .map_err(|error| CadenceError::Run { run, error })?,
        );
    }
    Ok(measured)
}

#[cfg(test)]
#[path = "reset_test.rs"]
mod reset_test;
