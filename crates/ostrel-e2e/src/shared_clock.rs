//! The clock the nodes of a manual-clock cluster share, and the file a scenario moves it through.
//!
//! Every node of the cluster reads a clock plus an offset kept in the file, so a scenario that adds to the offset
//! moves the time of all nodes, and the time the Backend takes from them, by the same amount. Each node process
//! takes the move up by itself. Whether time passes by itself between moves depends on how the file was made.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_proto::identifiers::Ts;

/// The environment variable that names the offset file a node reads its clock from.
pub const CLOCK_FILE_VAR: &str = "OSTREL_E2E_CLOCK_FILE";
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
}

/// The offset file, as the scenario that moves the clock sees it.
#[derive(Debug, Clone)]
pub struct ClockFile {
    path: PathBuf,
}

impl ClockFile {
    /// Makes the file, holding no offset.
    pub fn create(path: PathBuf) -> Result<Self, ClockFileError> {
        let file = Self { path };
        file.write(0)?;
        Ok(file)
    }

    /// Makes the file, holding no offset, for a cluster whose clocks stand still between its moves: it also
    /// holds the time the clocks start at, which is now.
    pub fn create_frozen(path: PathBuf) -> Result<Self, ClockFileError> {
        write_whole(&made_at_path(&path), SystemClock.now().unix_micros())?;
        Self::create(path)
    }

    /// The file a cluster already made.
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// The time the clocks of a frozen cluster started at; none for a cluster whose clocks flow.
    pub fn started_at(&self) -> Option<Ts> {
        made_at(&self.path)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Says that the process `pid` has read Backend time again with the clock at `offset`, so that its own
    /// timestamps are in the new time.
    pub fn acknowledge(&self, pid: u32, offset: Duration) -> Result<(), ClockFileError> {
        let micros =
            i64::try_from(offset.as_micros()).map_err(|_overflow| ClockFileError::Overflow)?;
        write_whole(&self.acknowledgement_path(pid), micros)
    }

    /// The offset the process `pid` last said it had read, if it said so.
    pub fn acknowledged(&self, pid: u32) -> Option<Duration> {
        let content = std::fs::read_to_string(self.acknowledgement_path(pid)).ok()?;
        let micros = u64::try_from(parse(&content)?).ok()?;
        Some(Duration::from_micros(micros))
    }

    fn acknowledgement_path(&self, pid: u32) -> PathBuf {
        self.path
            .with_file_name(format!("{ACKNOWLEDGEMENT_PREFIX}{pid}"))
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
/// On a clock that stands still the node's local clock is the same clock and the time its scripts hand the
/// Backend, so one move of it is one move of both. On a clock that flows, the node clock is put ahead first (by
/// the offset floor), `clock` (the time the scripts of this process hand the Backend) moves second, and the node
/// clock reads Backend time last, so a reaper that finds an entry due in the moved time never computes an instant
/// of its own in the time before the move. The node clocks are then asked to read Backend time again, and the move
/// is acknowledged once every one of them has.
pub fn follow_advances(path: PathBuf, clock: Arc<FileClock>) {
    let file = ClockFile::at(path);
    let pid = std::process::id();
    std::thread::spawn(move || {
        let mut seen = None;
        loop {
            if let Ok(offset) = file.offset()
                && seen != Some(offset)
            {
                if !clock.stands_still()
                    && let Ok(micros) = i64::try_from(offset.as_micros())
                {
                    ostrel_core::node_clock::forced_refresh::raise_offset_floor(micros);
                }
                clock.adopt(offset);
                let request = ostrel_core::node_clock::forced_refresh::request();
                while ostrel_core::node_clock::forced_refresh::refreshed() < request {
                    std::thread::sleep(LOOK_INTERVAL);
                }
                drop(file.acknowledge(pid, offset));
                seen = Some(offset);
            }
            std::thread::sleep(LOOK_INTERVAL);
        }
    });
}

fn parse(content: &str) -> Option<i64> {
    content
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|micros| *micros >= 0)
}

/// The time a node process reads.
///
/// On a cluster whose file was made frozen it is the node's own local time and the time its scripts hand the
/// Backend: the time the file was made plus the offset the process has adopted, which never goes back. It
/// stands still between the moves of the file and moves only when it is told to, so that the process decides when
/// its time moves, and a sleeper on it ends when an adoption reaches its instant.
///
/// On any other cluster it is the system clock plus the adopted offset, so that time still passes by itself
/// between moves, and a sleeper on it sleeps on the runtime's timer. See [`follow_advances`].
#[derive(Debug)]
pub struct FileClock {
    start: Option<Ts>,
    clock: ManualClock,
    flowing_offset_micros: AtomicI64,
}

impl FileClock {
    /// A clock at the offset the file at `path` holds now: from the time the file was made where it was made
    /// frozen, from the system clock where it was not or is gone.
    pub fn new(path: impl AsRef<std::path::Path>) -> Self {
        let path = path.as_ref();
        let held = std::fs::read_to_string(path)
            .ok()
            .and_then(|content| parse(&content))
            .unwrap_or(0);
        let start = made_at(path);
        let clock = Self {
            start,
            clock: ManualClock::new(start.unwrap_or(Ts::UNIX_EPOCH)),
            flowing_offset_micros: AtomicI64::new(0),
        };
        if let Ok(micros) = u64::try_from(held) {
            clock.adopt(Duration::from_micros(micros));
        }
        clock
    }

    /// Whether the clock stands still between the moves of the file.
    pub fn stands_still(&self) -> bool {
        self.start.is_some()
    }

    /// Moves the clock to `offset` ahead of where it started, unless it is further ahead already or no time is
    /// that far ahead.
    pub fn adopt(&self, offset: Duration) {
        let Ok(micros) = i64::try_from(offset.as_micros()) else {
            return;
        };
        match self.start {
            Some(start) => {
                let adopted = start
                    .unix_micros()
                    .checked_add(micros)
                    .and_then(|micros| Ts::try_from(micros).ok());
                if let Some(adopted) = adopted
                    && adopted > self.clock.now()
                {
                    self.clock.set(adopted).unwrap_or_default();
                }
            }
            None => {
                self.flowing_offset_micros
                    .fetch_max(micros, Ordering::SeqCst);
            }
        }
    }
}

impl Clock for FileClock {
    fn now(&self) -> Ts {
        if self.start.is_some() {
            return self.clock.now();
        }
        let system = SystemClock.now();
        system
            .unix_micros()
            .checked_add(self.flowing_offset_micros.load(Ordering::SeqCst))
            .and_then(|micros| Ts::try_from(micros).ok())
            .unwrap_or(system)
    }

    fn sleep_until(&self, until: Ts) -> ostrel_backend::Sleep<'_> {
        if self.start.is_some() {
            return self.clock.sleep_until(until);
        }
        let remaining = until.unix_micros().saturating_sub(self.now().unix_micros());
        match u64::try_from(remaining) {
            Ok(micros) if micros > 0 => Box::pin(tokio::time::sleep(Duration::from_micros(micros))),
            _ => Box::pin(std::future::ready(())),
        }
    }
}

#[cfg(test)]
#[path = "shared_clock_test.rs"]
mod shared_clock_test;
