//! The clock the nodes of a manual-clock cluster share, and the file a scenario moves it through.
//!
//! Every node of the cluster reads a clock plus an offset kept in the file, so a scenario that adds to the offset
//! moves the time of all nodes, and the time the Backend takes from them, by the same amount. Each node process
//! takes the move up by itself. Whether time passes by itself between moves depends on how the file was made.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_proto::identifiers::Ts;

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
    let staged = path.with_extension("staged");
    std::fs::write(&staged, micros.to_string())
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

/// How often the node process looks at the offset file for an advance.
const LOOK_INTERVAL: Duration = Duration::from_millis(5);

/// Carries every move of the offset file into this process, and says so in the acknowledgement file of the
/// process once it has. Run by the end-to-end node binary, which is the only process that reads a manual clock.
///
/// The node's local clock is the same clock as the time its scripts hand the Backend, so one move of it is one
/// move of both. The node clocks are then asked to read Backend time again, and the move is acknowledged once
/// every one of them has.
///
/// A file the process cannot read, or a move it cannot carry into its clock, ends the process: a node that
/// went on with a clock that stopped following the scenario would fail the scenario in some other way.
pub fn follow_advances(path: PathBuf, token: String, clock: Arc<FileClock>) {
    let file = ClockFile::at(path);
    std::thread::spawn(move || {
        let mut seen = None;
        loop {
            step(&file, &clock, &token, &mut seen, || {
                let request = ostrel_core::node_clock::forced_refresh::request();
                while ostrel_core::node_clock::forced_refresh::refreshed() < request {
                    std::thread::sleep(LOOK_INTERVAL);
                }
            })
            .unwrap_or_else(|error| stop(&error));
            std::thread::sleep(LOOK_INTERVAL);
        }
    });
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
/// when an adoption reaches its instant. See [`follow_advances`].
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
