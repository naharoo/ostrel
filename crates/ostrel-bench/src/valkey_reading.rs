//! What the Backend's own `INFO` says it used over a row: its CPU and the commands it ran.

use crate::command_stats::{CommandStats, CommandStatsError};
use crate::decomposition::{CpuError, CpuMicros, RedisCpuError};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadingError {
    #[error("the INFO report of the Backend has no {0} section: the row is not measured")]
    NoSection(&'static str),
    #[error("the CPU of the Backend: {0}")]
    Cpu(CpuError),
    #[error("the CPU report of the Backend: {0}")]
    CpuReport(RedisCpuError),
    #[error("the command counters of the Backend: {0}")]
    Commands(CommandStatsError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    cpu: CpuMicros,
    commands: CommandStats,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub cpu: CpuMicros,
    pub calls: u64,
    pub usec: u64,
}

impl Reading {
    pub fn parse(_report: &str) -> Result<Self, ReadingError> {
        Err(ReadingError::NoSection("CPU"))
    }

    pub fn since(&self, _earlier: &Self) -> Result<Delta, ReadingError> {
        Err(ReadingError::NoSection("CPU"))
    }
}

impl Delta {
    pub fn line(&self, _over: &str) -> String {
        String::new()
    }
}

#[cfg(test)]
#[path = "valkey_reading_test.rs"]
mod valkey_reading_test;
