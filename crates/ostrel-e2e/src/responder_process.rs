//! A responder that runs as a process of its own, which a scenario can kill.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, ChildStdin, Command};

use crate::node::{ExitError, Logs};
use crate::responder_args::ResponderArgs;
use crate::wait::{GRACE, Stalled, bounded, until};

/// A responder process, killed when this value is dropped.
pub struct ResponderProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    pub events: Logs,
}

impl ResponderProcess {
    pub fn start(binary: &Path, args: &ResponderArgs) -> std::io::Result<Self> {
        let mut child = Command::new(binary)
            .args(args.to_args())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let events = Logs::default();
        if let Some(stdout) = child.stdout.take() {
            events.collect_from(stdout);
        }
        if let Some(stderr) = child.stderr.take() {
            events.collect_from(stderr);
        }
        let stdin = child.stdin.take();
        Ok(Self {
            child,
            stdin,
            events,
        })
    }

    /// Waits until the responder reports `event`, such as `started o-1`.
    pub async fn event(
        &self,
        what: &'static str,
        event: &str,
        within: Duration,
    ) -> Result<(), Stalled> {
        until(what, within, || async {
            self.events
                .lines()
                .iter()
                .any(|line| line == event)
                .then_some(())
        })
        .await
    }

    /// How many times the responder reported `event`.
    pub fn count(&self, event: &str) -> usize {
        self.events
            .lines()
            .iter()
            .filter(|line| line.as_str() == event)
            .count()
    }

    /// Lets the handlers waiting at the gate `name` through.
    pub async fn release(&mut self, name: &str) -> std::io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(std::io::Error::other("the responder reads no more input"));
        };
        stdin
            .write_all(format!("release {name}\n").as_bytes())
            .await?;
        stdin.flush().await
    }

    /// Ends the responder with `SIGKILL`.
    pub async fn kill(&mut self) -> std::io::Result<ExitStatus> {
        self.child.kill().await?;
        let status = self.child.wait().await?;
        self.events
            .completed_after_exit(status, GRACE)
            .await
            .map_err(std::io::Error::other)
    }

    /// Asks the responder to drain: `SIGTERM`.
    pub fn terminate(&self) -> std::io::Result<()> {
        let pid = self
            .child
            .id()
            .ok_or_else(|| std::io::Error::other("the responder has already exited"))?;
        let sent = std::process::Command::new("kill")
            .arg("-TERM")
            .arg(pid.to_string())
            .status()?;
        sent.success()
            .then_some(())
            .ok_or_else(|| std::io::Error::other(format!("kill -TERM {pid} failed")))
    }

    pub async fn exited_within(&mut self, within: Duration) -> Result<ExitStatus, ExitError> {
        let ended = bounded("the responder exiting", within, self.child.wait()).await?;
        let status = ended.map_err(|_unwaitable| Stalled {
            what: "the responder exiting",
            within,
        })?;
        Ok(self.events.completed_after_exit(status, GRACE).await?)
    }
}
