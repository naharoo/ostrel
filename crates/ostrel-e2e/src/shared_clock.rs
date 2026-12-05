//! The clock the nodes of a manual-clock cluster share, and the file a scenario moves it through.
//!
//! Every node of the cluster reads the system clock plus an offset kept in one file, so a scenario that adds
//! to the offset moves the time of all nodes, and the time the Backend takes from them, by the same amount at
//! once. Time still passes by itself between advances.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use ostrel_backend::{Clock, SystemClock};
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

    pub fn path(&self) -> &std::path::Path {
        &self.path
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
        let staged = self.path.with_extension("staged");
        std::fs::write(&staged, micros.to_string())
            .and_then(|()| std::fs::rename(&staged, &self.path))
            .map_err(|error| ClockFileError::Io(error.to_string()))
    }
}

fn parse(content: &str) -> Option<i64> {
    content
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|micros| *micros >= 0)
}

/// The clock of a node: the system clock plus the offset in the file, which never goes back.
#[derive(Debug)]
pub struct FileClock {
    path: PathBuf,
    offset_micros: AtomicI64,
}

impl FileClock {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            offset_micros: AtomicI64::new(0),
        }
    }

    /// The largest offset this clock has read: a file that is gone, unreadable or lower leaves it where it was.
    fn offset(&self) -> i64 {
        if let Some(read) = std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|content| parse(&content))
        {
            self.offset_micros.fetch_max(read, Ordering::SeqCst);
        }
        self.offset_micros.load(Ordering::SeqCst)
    }
}

impl Clock for FileClock {
    fn now(&self) -> Ts {
        let system = SystemClock.now();
        system
            .unix_micros()
            .checked_add(self.offset())
            .and_then(|micros| Ts::try_from(micros).ok())
            .unwrap_or(system)
    }
}

#[cfg(test)]
#[path = "shared_clock_test.rs"]
mod shared_clock_test;
