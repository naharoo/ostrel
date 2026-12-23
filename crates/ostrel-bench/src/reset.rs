//! The reset of the Backend before each benchmark of the remote rig: a command the environment provides, run and
//! waited for, after which the nodes are found again. A reset replaces the tasks, so the processes and the addresses
//! the rig knew are gone: everything the rig holds of a node is established anew from what the nodes are now.

use std::time::Duration;

pub trait ResetRunner {
    /// Runs the reset command to its end: its exit code, none where a signal ended it.
    fn run(&self) -> impl Future<Output = Result<Option<i32>, String>>;
}

/// What one try at establishing the rig on the nodes as they are now came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Attempt<R> {
    Ready(R),
    /// The nodes are not as they must be yet (too few resolved, one not ready, a connection refused): try again.
    NotYet(String),
    /// The nodes are as they are and are not to be measured (outside the support window): never tried again.
    Refused(String),
}

pub trait Fleet {
    type Rig;

    /// Resolves the nodes, checks every one is ready and inside the support window, takes the tokens and connects.
    fn establish(&self) -> impl Future<Output = Attempt<Self::Rig>>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResetError {
    #[error("the reset command could not be started: {0}")]
    NotStarted(String),
    #[error("{}", exit_text(*.0))]
    Failed(Option<i32>),
    #[error("the nodes were not ready after the reset, in {attempts} attempts; the last: {last}")]
    NotReady { attempts: usize, last: String },
    #[error(
        "the nodes were not found at the start, in {attempts} attempts, before any reset ran; the last: {last}; a reset that failed after it stopped the nodes leaves the fleet down"
    )]
    NotFoundAtStart { attempts: usize, last: String },
    #[error("{0}")]
    Refused(String),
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

/// Runs the reset command, which a non-zero exit fails with its status, then establishes the rig on the nodes as
/// they are: tried up to `attempts` times, `pace` apart, until one is ready; a refusal ends it at once.
pub async fn reset<R: ResetRunner, F: Fleet>(
    runner: &R,
    fleet: &F,
    attempts: usize,
    pace: Duration,
) -> Result<F::Rig, ResetError> {
    match runner.run().await.map_err(ResetError::NotStarted)? {
        Some(0) => {}
        other => return Err(ResetError::Failed(other)),
    }
    try_establish(fleet, attempts, pace)
        .await
        .map_err(|failure| match failure {
            Unestablished::Refused(why) => ResetError::Refused(why),
            Unestablished::NotReady { attempts, last } => ResetError::NotReady { attempts, last },
        })
}

/// Establishes the rig on the nodes as they are before any reset ran: tried up to `attempts` times, `pace` apart,
/// until one is ready; a refusal ends it at once, and nodes never found are named as not found at the start.
pub async fn establish<F: Fleet>(
    fleet: &F,
    attempts: usize,
    pace: Duration,
) -> Result<F::Rig, ResetError> {
    try_establish(fleet, attempts, pace)
        .await
        .map_err(|failure| match failure {
            Unestablished::Refused(why) => ResetError::Refused(why),
            Unestablished::NotReady { attempts, last } => {
                ResetError::NotFoundAtStart { attempts, last }
            }
        })
}

enum Unestablished {
    Refused(String),
    NotReady { attempts: usize, last: String },
}

async fn try_establish<F: Fleet>(
    fleet: &F,
    attempts: usize,
    pace: Duration,
) -> Result<F::Rig, Unestablished> {
    let mut last = String::new();
    for attempt in 1..=attempts {
        match fleet.establish().await {
            Attempt::Ready(rig) => return Ok(rig),
            Attempt::Refused(why) => return Err(Unestablished::Refused(why)),
            Attempt::NotYet(why) => last = why,
        }
        if attempt < attempts {
            tokio::time::sleep(pace).await;
        }
    }
    Err(Unestablished::NotReady { attempts, last })
}

/// The runs of one benchmark, after one reset and not one before each run: they share the rig the reset
/// established. A run that fails ends the benchmark, naming the run.
pub async fn benchmark_runs<R: ResetRunner, F: Fleet, T, E>(
    runner: &R,
    fleet: &F,
    attempts: usize,
    pace: Duration,
    runs: usize,
    mut measure: impl AsyncFnMut(&F::Rig, usize) -> Result<T, E>,
) -> Result<Vec<T>, CadenceError<E>> {
    let rig = reset(runner, fleet, attempts, pace)
        .await
        .map_err(CadenceError::Reset)?;
    let mut measured = Vec::with_capacity(runs);
    for run in 1..=runs {
        measured.push(
            measure(&rig, run)
                .await
                .map_err(|error| CadenceError::Run { run, error })?,
        );
    }
    Ok(measured)
}

#[cfg(test)]
#[path = "reset_test.rs"]
mod reset_test;
