//! The clock the nodes of a manual-clock cluster share, and the file a scenario moves it through.
//!
//! Every node of the cluster reads a clock plus an offset kept in the file, so a scenario that adds to the offset
//! moves the time of all nodes, and the time the Backend takes from them, by the same amount. Each node process
//! takes the move up by itself. Whether time passes by itself between moves depends on how the file was made.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_core::armed_waits::Waits;
use ostrel_gateway_proto::identifiers::Ts;

use crate::armed_loops::Answer;
use crate::probe;

/// The environment variable that names the offset file a node reads its clock from.
pub const CLOCK_FILE_VAR: &str = "OSTREL_E2E_CLOCK_FILE";
/// The environment variable that names one launch of a node process, under which it acknowledges the moves of the
/// clock. A process id is no name for it: a node that starts later may be given the id of one that ended.
pub const CLOCK_TOKEN_VAR: &str = "OSTREL_E2E_CLOCK_TOKEN";
/// The name of the offset file in the directory of a cluster.
pub const CLOCK_FILE_NAME: &str = "clock-offset";

/// Why the offset file cannot be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClockFileError {
    #[error("the clock file cannot be used: {0}")]
    Io(String),
    #[error("the clock file holds `{content}`, which is no offset in microseconds")]
    Unreadable { content: String },
    #[error("the advance passes the largest time there is")]
    Overflow,
    #[error("the clock cannot be moved: {0}")]
    Move(#[from] ostrel_backend::ManualClockError),
    #[error("the launch {token} has no probe to ask")]
    NoProbe { token: String },
    #[error("the probe of the node failed: {0}")]
    Probe(#[from] probe::ProbeError),
}

/// The offset file, as the scenario that moves the clock sees it.
#[derive(Debug, Clone)]
pub struct ClockFile {
    path: PathBuf,
}

impl ClockFile {
    /// Makes the file, holding no offset, and records beside it the time every clock of the cluster starts at,
    /// which is now.
    pub fn create(path: PathBuf) -> Result<Self, ClockFileError> {
        write_whole(&made_at_path(&path), SystemClock.now().unix_micros())?;
        let file = Self { path };
        file.write(0)?;
        Ok(file)
    }

    /// The file a cluster already made.
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// The time the clocks of the cluster started at, if the file records it.
    pub fn started_at(&self) -> Option<Ts> {
        made_at(&self.path)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Says that the launch `token` has read Backend time again with the clock at `offset`, so that its own
    /// timestamps are in the new time.
    pub fn acknowledge(&self, token: &str, offset: Duration) -> Result<(), ClockFileError> {
        let micros =
            i64::try_from(offset.as_micros()).map_err(|_overflow| ClockFileError::Overflow)?;
        write_whole(&self.acknowledgement_path(token), micros)
    }

    /// The offset the launch `token` last said it had read, if it said so.
    pub fn acknowledged(&self, token: &str) -> Option<Duration> {
        let content = std::fs::read_to_string(self.acknowledgement_path(token)).ok()?;
        let micros = u64::try_from(parse(&content)?).ok()?;
        Some(Duration::from_micros(micros))
    }

    /// Records the port the probe of the launch `token` listens on, whole.
    pub fn write_probe_port(&self, token: &str, port: u16) -> Result<(), ClockFileError> {
        write_text(&self.probe_path(token), &port.to_string())
    }

    /// The port the probe of the launch `token` listens on, if it recorded one.
    pub fn probe_port(&self, token: &str) -> Result<Option<u16>, ClockFileError> {
        match std::fs::read_to_string(self.probe_path(token)) {
            Ok(content) => content
                .trim()
                .parse()
                .map(Some)
                .map_err(|_unreadable| ClockFileError::Unreadable { content }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ClockFileError::Io(error.to_string())),
        }
    }

    /// Asks the node of the launch `token` for its loops and tallies; the answer is taken after the ask.
    pub fn answer(&self, token: &str) -> Result<Answer, ClockFileError> {
        let port = self
            .probe_port(token)?
            .ok_or_else(|| ClockFileError::NoProbe {
                token: token.to_owned(),
            })?;
        Ok(probe::ask(port, token)?)
    }

    /// As [`ClockFile::answer`], on a thread of the blocking pool, so that an ask of a node that does not answer
    /// holds no worker of the runtime that a wait on it is running on.
    pub async fn answer_off_the_runtime(&self, token: &str) -> Result<Answer, ClockFileError> {
        let (file, token) = (self.clone(), token.to_owned());
        tokio::task::spawn_blocking(move || file.answer(&token))
            .await
            .map_err(|error| ClockFileError::Io(error.to_string()))?
    }

    /// Tells the node of the launch `token`, if its probe is up, that the offset file changed. A node whose probe
    /// is not up yet reads the file itself once it is.
    pub fn nudge(&self, token: &str) -> Result<(), ClockFileError> {
        match self.probe_port(token)? {
            Some(port) => Ok(probe::nudge(port)?),
            None => Ok(()),
        }
    }

    /// As [`ClockFile::nudge`], except that a refusal means the node may be ending, since a probe closes before
    /// its process is gone: it waits, for at most `within`, for `has_exited` to say the process is gone, and
    /// fails with the refusal only if the process is still there after that.
    pub async fn nudge_a_node_that_may_be_ending(
        &self,
        token: &str,
        has_exited: impl Fn() -> bool,
        within: Duration,
    ) -> Result<(), ClockFileError> {
        match self.nudge(token) {
            Err(refused @ ClockFileError::Probe(probe::ProbeError::Io(_))) => crate::wait::until(
                "the node ending after its probe refused",
                within,
                || async { has_exited().then_some(()) },
            )
            .await
            .map_err(|_stalled| refused),
            reached => reached,
        }
    }

    /// Completes once the launch `token` acknowledged a move to `reached` or later, or once it is no one to wait
    /// for: `is_running` says its process is gone, or its probe refuses the nudge. Fails at `within` otherwise.
    pub async fn until_acknowledged(
        &self,
        what: &'static str,
        token: &str,
        reached: Duration,
        is_running: impl Fn() -> bool,
        within: Duration,
    ) -> Result<(), crate::wait::Stalled> {
        crate::wait::until(what, within, || async {
            let read = self.acknowledged(token).is_some_and(|read| read >= reached);
            (read || !is_running() || self.nudge(token).is_err()).then_some(())
        })
        .await
    }

    fn probe_path(&self, token: &str) -> PathBuf {
        self.path.with_file_name(format!("{PROBE_PREFIX}{token}"))
    }

    fn acknowledgement_path(&self, token: &str) -> PathBuf {
        self.path
            .with_file_name(format!("{ACKNOWLEDGEMENT_PREFIX}{token}"))
    }

    /// How far the clock is ahead of the system clock.
    pub fn offset(&self) -> Result<Duration, ClockFileError> {
        let content = std::fs::read_to_string(&self.path)
            .map_err(|error| ClockFileError::Io(error.to_string()))?;
        parse(&content)
            .and_then(|micros| u64::try_from(micros).ok())
            .map(Duration::from_micros)
            .ok_or(ClockFileError::Unreadable { content })
    }

    /// Moves the clock forward by `by`, for every clock that reads the file.
    pub fn advance(&self, by: Duration) -> Result<(), ClockFileError> {
        let current = i64::try_from(self.offset()?.as_micros())
            .map_err(|_overflow| ClockFileError::Overflow)?;
        let by = i64::try_from(by.as_micros()).map_err(|_overflow| ClockFileError::Overflow)?;
        self.write(current.checked_add(by).ok_or(ClockFileError::Overflow)?)
    }

    /// Writes the offset whole: a clock that reads while this runs sees the old offset or the new one.
    fn write(&self, micros: i64) -> Result<(), ClockFileError> {
        write_whole(&self.path, micros)
    }
}

fn write_whole(path: &std::path::Path, micros: i64) -> Result<(), ClockFileError> {
    write_text(path, &micros.to_string())
}

fn write_text(path: &std::path::Path, text: &str) -> Result<(), ClockFileError> {
    let staged = path.with_extension("staged");
    std::fs::write(&staged, text)
        .and_then(|()| std::fs::rename(&staged, path))
        .map_err(|error| ClockFileError::Io(error.to_string()))
}

/// The file that holds the time the offset file was made, which is where every clock of the cluster starts.
fn made_at_path(path: &std::path::Path) -> PathBuf {
    path.with_file_name(MADE_AT_NAME)
}

const MADE_AT_NAME: &str = "clock-made-at";

fn made_at(path: &std::path::Path) -> Option<Ts> {
    let content = std::fs::read_to_string(made_at_path(path)).ok()?;
    Ts::try_from(parse(&content)?).ok()
}

/// The start of the name of the file in which a node process says it has read an advance.
const ACKNOWLEDGEMENT_PREFIX: &str = "clock-ack-";

/// The start of the name of the file in which a node process records the port of its probe.
const PROBE_PREFIX: &str = "clock-probe-";

/// Starts the probe of this process, which the scenario asks for the loops and tallies of the node and tells that
/// the offset file moved. A message `advance` carries the move into the clock, waits for every clock of the
/// process to read Backend time again, and says so in the acknowledgement file of the process; the loops the move
/// woke read as awake before the acknowledgement, since the clock noted the wake when it adopted the offset. An
/// ask is answered from the loops and tallies read after the ask. Run by the end-to-end node binary, which is the
/// only process that reads a manual clock.
///
/// The port is recorded before the offset file is read once more, so that a move made before the record is read
/// by the process and a move made after it is messaged.
///
/// The node's local clock is the same clock as the time its scripts hand the Backend, so one move of it is one
/// move of both.
///
/// A file the process cannot read, or a move it cannot carry into its clock, ends the process: a node that
/// went on with a clock that stopped following the scenario would fail the scenario in some other way.
pub fn serve_probe(
    path: PathBuf,
    token: &str,
    clock: Arc<FileClock>,
    until_refreshed: Arc<dyn Fn() + Send + Sync>,
    release: Arc<dyn Fn() + Send + Sync>,
) -> Result<probe::Served, ClockFileError> {
    let file = ClockFile::at(path);
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|error| ClockFileError::Io(error.to_string()))?;
    let seen = Arc::new(Mutex::new(None));
    let advance: Arc<dyn Fn() + Send + Sync> = {
        let (file, token) = (file.clone(), token.to_owned());
        Arc::new(move || {
            let mut seen = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            step(&file, &clock, &token, &mut seen, || until_refreshed())
                .unwrap_or_else(|error| stop(&error));
        })
    };
    let source: Arc<dyn Fn() -> Answer + Send + Sync> = Arc::new(|| Answer {
        loops: Waits::process().snapshot(),
        tallies: Waits::process().tallies(),
    });
    let served = probe::serve_releasing(&listener, token, source, Arc::clone(&advance), release)
        .map_err(|error| ClockFileError::Io(error.to_string()))?;
    file.write_probe_port(token, served.port())?;
    std::thread::spawn(move || advance());
    Ok(served)
}

/// One look at the offset file: a new offset is carried into the clock, `until_refreshed` returns once the
/// node's clocks have read Backend time again, and only then is the offset acknowledged under `token`.
fn step(
    file: &ClockFile,
    clock: &FileClock,
    token: &str,
    seen: &mut Option<Duration>,
    until_refreshed: impl FnOnce(),
) -> Result<(), ClockFileError> {
    let Some(offset) = look(file, clock, seen)? else {
        return Ok(());
    };
    until_refreshed();
    file.acknowledge(token, offset)
}

#[expect(
    clippy::exit,
    clippy::print_stderr,
    reason = "a thread that cannot follow the clock has to end the whole process, and says why on the stream a test collects"
)]
fn stop(error: &ClockFileError) -> ! {
    eprintln!("the clock of the cluster cannot be followed: {error}");
    std::process::exit(1)
}

/// Reads the offset file once and carries the offset into the clock if it is one this process has not seen;
/// the offset it carried, if any.
fn look(
    file: &ClockFile,
    clock: &FileClock,
    seen: &mut Option<Duration>,
) -> Result<Option<Duration>, ClockFileError> {
    let offset = file.offset()?;
    if *seen == Some(offset) {
        return Ok(None);
    }
    clock.adopt(offset)?;
    *seen = Some(offset);
    Ok(Some(offset))
}

fn parse(content: &str) -> Option<i64> {
    content
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|micros| *micros >= 0)
}

/// The time a node process reads: the time the file was made plus the offset the process has adopted, which
/// never goes back. It is the node's own local time and the time its scripts hand the Backend, and it stands
/// still between the moves of the file and moves only when the process adopts an offset, so a sleeper on it ends
/// when an adoption reaches its instant. See [`serve_probe`].
#[derive(Debug)]
pub struct FileClock {
    start: Ts,
    clock: ManualClock,
}

impl FileClock {
    /// A clock at the offset the file at `path` holds now, counted from the time the file was made; from the
    /// system clock's reading now where the file records none.
    pub fn new(path: impl AsRef<std::path::Path>) -> Result<Self, ClockFileError> {
        let path = path.as_ref();
        let held = match std::fs::read_to_string(path) {
            Ok(content) => parse(&content).ok_or(ClockFileError::Unreadable { content })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => return Err(ClockFileError::Io(error.to_string())),
        };
        let start = made_at(path).unwrap_or_else(|| SystemClock.now());
        let clock = Self {
            start,
            clock: ManualClock::new(start),
        };
        if let Ok(micros) = u64::try_from(held) {
            clock.adopt(Duration::from_micros(micros))?;
        }
        Ok(clock)
    }

    /// Moves the clock to `offset` ahead of where it started, unless it is further ahead already or no time is
    /// that far ahead.
    pub fn adopt(&self, offset: Duration) -> Result<(), ostrel_backend::ManualClockError> {
        let Ok(micros) = i64::try_from(offset.as_micros()) else {
            return Ok(());
        };
        let adopted = self
            .start
            .unix_micros()
            .checked_add(micros)
            .and_then(|micros| Ts::try_from(micros).ok());
        if let Some(adopted) = adopted
            && adopted > self.clock.now()
        {
            self.clock.set(adopted)?;
        }
        Ok(())
    }
}

impl FileClock {
    /// How far the clock is ahead of where it started.
    pub fn elapsed(&self) -> Duration {
        let micros = self
            .clock
            .now()
            .unix_micros()
            .saturating_sub(self.start.unix_micros());
        Duration::from_micros(u64::try_from(micros).unwrap_or(0))
    }

    /// The time `since_start` after the clock started, if any time is that far ahead.
    pub fn after_start(&self, since_start: Duration) -> Option<Ts> {
        let micros = i64::try_from(since_start.as_micros()).ok()?;
        Ts::try_from(self.start.unix_micros().checked_add(micros)?).ok()
    }
}

impl Clock for FileClock {
    fn now(&self) -> Ts {
        self.clock.now()
    }

    fn sleep_until(&self, until: Ts) -> ostrel_backend::Sleep<'_> {
        self.clock.sleep_until(until)
    }
}

#[cfg(test)]
#[path = "shared_clock_test.rs"]
mod shared_clock_test;
