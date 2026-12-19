//! Runs a scenario: starts a scripted node and a driver, plays the steps, and reports the first thing that was
//! not as the scenario says, or what the client did that no step accounts for.

use std::time::Duration;

use crate::scenario::Scenario;

/// How a scenario is run.
#[derive(Debug, Clone)]
pub struct Options {
    /// The shell command that starts the driver of the SDK under test.
    pub driver_command: String,
    /// How long a step waits before the run fails saying what it waited for, which decides how long a failure
    /// takes to be reported and nothing else.
    pub bound: Duration,
}

/// Why a scenario failed, in words a person can act on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Failure {
    pub message: String,
}

/// Plays `scenario` against a driver and a scripted node of its own.
pub async fn run(scenario: &Scenario, options: &Options) -> Result<(), Failure> {
    let _ = (scenario, options);
    Err(Failure {
        message: "not implemented".to_owned(),
    })
}
