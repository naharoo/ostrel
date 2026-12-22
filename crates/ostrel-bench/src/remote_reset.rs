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
        let status = tokio::process::Command::new("sh")
            .args(["-c", &self.command])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .map_err(|error| error.to_string())?;
        Ok(status.code())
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
    async fn until_ready(&self, node: &str) -> Result<(), NotReady> {
        for poll in 1..=self.polls {
            let answered = self.http.get(format!("{node}/readyz")).send().await;
            if answered.is_ok_and(|answer| answer.status().as_u16() == 200) {
                return Ok(());
            }
            if poll < self.polls {
                tokio::time::sleep(self.pace).await;
            }
        }
        Err(NotReady)
    }
}

#[cfg(test)]
#[path = "remote_reset_test.rs"]
mod remote_reset_test;
