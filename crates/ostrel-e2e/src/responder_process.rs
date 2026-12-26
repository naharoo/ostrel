//! A responder that runs as a process of its own, which a scenario can kill.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;

use crate::node::{ExitError, Logs};
use crate::responder_args::{FollowedClock, ResponderArgs};
use crate::wait::{GRACE, Stalled, bounded, until};

/// What a scenario asked of a responder's log that it did not show.
#[derive(Debug, thiserror::Error)]
pub enum CountError {
    #[error(
        "{event:?} was not reported {wanted} times within {within:?}; the responder said: {seen:?}"
    )]
    NotReached {
        event: String,
        wanted: usize,
        within: Duration,
        seen: Vec<String>,
    },
    #[error("{event:?} was reported {found} times, not {wanted}; the responder said: {seen:?}")]
    Counted {
        event: String,
        wanted: usize,
        found: usize,
        seen: Vec<String>,
    },
    #[error(
        "the responder did not hand back the fence {fence:?} within {within:?}; it said: {seen:?}"
    )]
    NotFenced {
        fence: String,
        within: Duration,
        seen: Vec<String>,
    },
}

/// The line the responder process says once the node holds every registration of it.
pub const READY_LINE: &str = "ready";

/// What precedes the reason on the line the responder process says when it failed before it was ready.
pub const NOT_READY_PREFIX: &str = "not ready: ";

/// Why a responder process was not shown ready.
#[derive(Debug, thiserror::Error)]
pub enum ReadyError {
    #[error("the responder failed before it was ready: {reason}; it said: {seen:?}")]
    Refused { reason: String, seen: Vec<String> },
    #[error("the responder ended without saying it was ready; it said: {seen:?}")]
    Ended { seen: Vec<String> },
    #[error("the responder was not ready within {within:?}; it said: {seen:?}")]
    NotReached { within: Duration, seen: Vec<String> },
}

/// Whether a responder process is still running, which a handle of it does not keep alive: the process is
/// killed when its [`ResponderProcess`] is dropped.
#[derive(Debug, Clone)]
pub struct Liveness(Weak<Mutex<Child>>);

impl Liveness {
    /// A process whose handle is busy being killed or waited for is still running: those calls end, and release
    /// it, only when the process is gone.
    pub fn is_running(&self) -> bool {
        let Some(child) = self.0.upgrade() else {
            return false;
        };
        child
            .try_lock()
            .map_or(true, |mut child| matches!(child.try_wait(), Ok(None)))
    }
}

/// A responder process, killed when this value is dropped.
#[must_use = "a responder process is killed when its handle is dropped, so a scenario that relies on it keeps the handle"]
pub struct ResponderProcess {
    child: Arc<Mutex<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    fences: AtomicU64,
    clock_token: Option<String>,
    pub events: Logs,
}

impl ResponderProcess {
    pub fn start(binary: &Path, args: &ResponderArgs) -> std::io::Result<Self> {
        let mut command = Command::new(binary);
        command.args(args.to_args());
        Self::spawn(command)
    }

    /// Starts the responder that is the executable `binary` with `arguments`, such as a fixture of another
    /// language, which says it is ready and ends on `SIGTERM` as this crate's own responder does.
    pub fn start_with(binary: &Path, arguments: &[String]) -> std::io::Result<Self> {
        let mut command = Command::new(binary);
        command.args(arguments);
        Self::spawn(command)
    }

    /// As [`ResponderProcess::start`], for a responder whose timers follow the manual clock `clock`.
    pub fn start_following(
        binary: &Path,
        args: &ResponderArgs,
        clock: &FollowedClock,
    ) -> std::io::Result<Self> {
        let mut command = Command::new(binary);
        command.args(args.to_args()).args(clock.to_args());
        let mut process = Self::spawn(command)?;
        process.clock_token = Some(clock.token.clone());
        Ok(process)
    }

    /// The name under which the process acknowledges the moves of the cluster's manual clock and answers asks
    /// about its timers, if it follows that clock.
    pub fn clock_token(&self) -> Option<&str> {
        self.clock_token.as_deref()
    }

    /// A handle that says whether the process is still running, which does not keep it alive.
    pub fn liveness(&self) -> Liveness {
        Liveness(Arc::downgrade(&self.child))
    }

    /// Starts a responder that is the process `command` describes, which answers a line `fence <token>` on its
    /// standard input with the same line on its standard output.
    pub fn spawn(mut command: Command) -> std::io::Result<Self> {
        let mut child = command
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
            child: Arc::new(Mutex::new(child)),
            stdin: Mutex::new(stdin),
            fences: AtomicU64::new(0),
            clock_token: None,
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

    /// Waits until the responder says that the node holds every registration of it, or says why it failed
    /// before that, or ends.
    pub async fn until_ready(&self, within: Duration) -> Result<(), ReadyError> {
        let outcome = until("the responder ready", within, || async {
            // Read before the lines: once the streams ended, the lines read after hold everything they said.
            let ended = self.events.ended();
            let lines = self.events.lines();
            for line in &lines {
                if line == READY_LINE {
                    return Some(Ok(()));
                }
                if let Some(reason) = line.strip_prefix(NOT_READY_PREFIX) {
                    return Some(Err(ReadyError::Refused {
                        reason: reason.to_owned(),
                        seen: lines.clone(),
                    }));
                }
            }
            ended.then_some(Err(ReadyError::Ended { seen: lines }))
        })
        .await;
        outcome.unwrap_or_else(|stalled| {
            Err(ReadyError::NotReached {
                within: stalled.within,
                seen: self.events.lines(),
            })
        })
    }

    /// Whether the responder has reported `event` at least once, a fact that stays true once it holds.
    pub fn has_reported(&self, event: &str) -> bool {
        self.reported(event) > 0
    }

    fn reported(&self, event: &str) -> usize {
        self.events
            .lines()
            .iter()
            .filter(|line| line.as_str() == event)
            .count()
    }

    /// Waits until the responder has reported `event` at least `times` times, which is a fact that stays true.
    pub async fn until_count(
        &self,
        event: &str,
        times: usize,
        within: Duration,
    ) -> Result<(), CountError> {
        until("the event counted", within, || async {
            (self.reported(event) >= times).then_some(())
        })
        .await
        .map_err(|_stalled| CountError::NotReached {
            event: event.to_owned(),
            wanted: times,
            within,
            seen: self.events.lines(),
        })
    }

    /// Makes everything the responder said before it read this line visible in its collected log: the
    /// responder answers the fence once everything it printed earlier is on its standard output, and the log is
    /// read in order. A responder that is gone, or that never reads the fence, has said everything once its
    /// streams have ended.
    async fn fence(&self) -> Result<(), CountError> {
        let fence = format!("fence {}", self.fences.fetch_add(1, Ordering::SeqCst));
        let written = {
            let mut stdin = self.stdin.lock().await;
            match stdin.as_mut() {
                Some(stdin) => write_line(stdin, &fence).await.is_ok(),
                None => false,
            }
        };
        until("the fence handed back", GRACE, || async {
            let handed_back = written && self.events.lines().contains(&fence);
            (handed_back || self.events.ended()).then_some(())
        })
        .await
        .map_err(|stalled| CountError::NotFenced {
            fence,
            within: stalled.within,
            seen: self.events.lines(),
        })
    }

    /// The lines the responder said until now that begin with `prefix`, in the order it said them, read after the
    /// responder handed back a fence: a line a handler printed before the caller got its answer is among them.
    pub async fn settled_lines(&self, prefix: &str) -> Result<Vec<String>, CountError> {
        self.fence().await?;
        Ok(self
            .events
            .lines()
            .into_iter()
            .filter(|line| line.starts_with(prefix))
            .collect())
    }

    /// How many times the responder reported `event` among everything it said until now, which is read after
    /// the responder handed back a fence: a line a handler printed before the caller got its answer is counted.
    pub async fn settled_count(&self, event: &str) -> Result<usize, CountError> {
        self.fence().await?;
        Ok(self.reported(event))
    }

    /// That the responder has reported `event` exactly `times` times by now: it is waited for until it reached
    /// `times`, and the count is read after a fence, so a further line printed before the fence fails it. That
    /// no further line comes later is for the scenario to establish by what it does afterwards.
    pub async fn exactly(&self, event: &str, times: usize) -> Result<(), CountError> {
        if times > 0 {
            self.until_count(event, times, GRACE).await?;
        }
        let found = self.settled_count(event).await?;
        if found == times {
            return Ok(());
        }
        Err(CountError::Counted {
            event: event.to_owned(),
            wanted: times,
            found,
            seen: self.events.lines(),
        })
    }

    /// Lets the handlers waiting at the gate `name` through.
    pub async fn release(&mut self, name: &str) -> std::io::Result<()> {
        let mut stdin = self.stdin.lock().await;
        let Some(stdin) = stdin.as_mut() else {
            return Err(std::io::Error::other("the responder reads no more input"));
        };
        write_line(stdin, &format!("release {name}")).await
    }

    /// Moves the responder's clock `by` ahead, which it reads as the clock its deadlines and its token's renewal
    /// are measured by.
    pub async fn advance_clock(&mut self, by: Duration) -> std::io::Result<()> {
        let mut stdin = self.stdin.lock().await;
        let Some(stdin) = stdin.as_mut() else {
            return Err(std::io::Error::other("the responder reads no more input"));
        };
        write_line(stdin, &format!("advance {}", by.as_millis())).await
    }

    /// Ends the responder with `SIGKILL`.
    pub async fn kill(&mut self) -> std::io::Result<ExitStatus> {
        let mut child = self.child.lock().await;
        child.kill().await?;
        let status = child.wait().await?;
        drop(child);
        self.events
            .completed_after_exit(status, GRACE)
            .await
            .map_err(std::io::Error::other)
    }

    /// Asks the responder to drain: `SIGTERM`.
    pub fn terminate(&self) -> std::io::Result<()> {
        let pid = self
            .child
            .try_lock()
            .map_err(|_ending| std::io::Error::other("the responder is already being ended"))?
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
        let child = Arc::clone(&self.child);
        let ended = bounded("the responder exiting", within, async move {
            child.lock().await.wait().await
        })
        .await?;
        let status = ended.map_err(|_unwaitable| Stalled {
            what: "the responder exiting",
            within,
        })?;
        Ok(self.events.completed_after_exit(status, GRACE).await?)
    }
}

async fn write_line(stdin: &mut ChildStdin, line: &str) -> std::io::Result<()> {
    stdin.write_all(format!("{line}\n").as_bytes()).await?;
    stdin.flush().await
}

#[cfg(test)]
#[path = "responder_process_test.rs"]
mod responder_process_test;
