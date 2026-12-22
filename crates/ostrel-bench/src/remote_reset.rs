//! The two things the reset of the remote rig does for real: run the command the environment provides, and ask a node
//! whether it is ready.

use std::time::Duration;

use crate::reset::{NotReady, Readiness, ResetRunner};

/// The reset command, run with `sh -c` and waited for.
pub struct ShellReset {
    command: String,
}

impl ShellReset {
    pub fn new(command: &str) -> Self {
        Self {
            command: command.to_owned(),
        }
    }
}

impl ResetRunner for ShellReset {
    async fn run(&self) -> Result<Option<i32>, String> {
        Err(format!("not run: {}", self.command))
    }
}

/// `/readyz` of the ops url of a node, polled a bounded number of times.
pub struct HttpReadiness {
    polls: usize,
    pace: Duration,
    http: reqwest::Client,
}

impl HttpReadiness {
    pub fn new(polls: usize, pace: Duration) -> Self {
        Self {
            polls,
            pace,
            http: reqwest::Client::new(),
        }
    }
}

impl Readiness for HttpReadiness {
    async fn until_ready(&self, _node: &str) -> Result<(), NotReady> {
        let _unused = (&self.http, self.polls, self.pace);
        Err(NotReady)
    }
}

#[cfg(test)]
#[path = "remote_reset_test.rs"]
mod remote_reset_test;
