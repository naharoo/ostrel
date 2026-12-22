//! The two things the reset of the remote rig does for real: run the command the environment provides, and ask a node
//! whether it is ready. Each is bounded by what it can observe: a request has a timeout, a command has a bound that
//! ends its whole process group.

use std::time::Duration;

use crate::reset::ResetRunner;

/// The reset command, run with `sh -c` and waited for, up to `bound`.
pub struct ShellReset {
    command: String,
    bound: Duration,
}

impl ShellReset {
    pub fn new(command: &str, bound: Duration) -> Self {
        Self {
            command: command.to_owned(),
            bound,
        }
    }
}

impl ResetRunner for ShellReset {
    async fn run(&self) -> Result<Option<i32>, String> {
        let mut command = tokio::process::Command::new("sh");
        command
            .args(["-c", &self.command])
            .stdin(std::process::Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let mut group = KillOnDrop(child.id());
        let status = tokio::time::timeout(self.bound, child.wait())
            .await
            .map_err(|_elapsed| {
                format!(
                    "the reset command did not end within {:?}: it was stopped",
                    self.bound
                )
            })?
            .map_err(|error| error.to_string())?;
        group.disarm();
        Ok(status.code())
    }
}

/// The process group of the reset command, killed with everything in it when this is dropped armed: a bound that
/// ends the shell alone would leave the programs the script started (the AWS CLI) acting on the service.
struct KillOnDrop(Option<u32>);

impl KillOnDrop {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let Some(group) = self.0 else {
            return;
        };
        drop(
            std::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{group}")])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status(),
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotReady;

/// `/readyz` of the ops url of a node, asked a bounded number of times, each ask bounded by `timeout`.
pub struct HttpReadiness {
    polls: usize,
    pace: Duration,
    http: reqwest::Client,
}

impl HttpReadiness {
    /// A client whose connection and whole request give up after `timeout`.
    pub fn new(polls: usize, pace: Duration, timeout: Duration) -> Result<Self, reqwest::Error> {
        Ok(Self {
            polls,
            pace,
            http: reqwest::Client::builder()
                .connect_timeout(timeout)
                .timeout(timeout)
                .build()?,
        })
    }

    pub async fn until_ready(&self, node: &str) -> Result<(), NotReady> {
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
