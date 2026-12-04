//! The logs a node and every subcommand write.

use tracing::subscriber::SetGlobalDefaultError;
use tracing_subscriber::fmt;

use crate::cli::{LogFormat, LogLevel};

/// Installs the logger for this process, in the format and at the level the command line asks for.
///
/// It is installed before the config is read, so that the abort of a node whose config is broken is logged
/// like everything else it would have logged.
pub fn install(format: LogFormat, level: LogLevel) -> Result<(), SetGlobalDefaultError> {
    let logs = fmt::Subscriber::builder().with_max_level(level.filter());
    match format {
        LogFormat::Json => tracing::subscriber::set_global_default(logs.json().finish()),
        LogFormat::Text => tracing::subscriber::set_global_default(logs.finish()),
    }
}

#[cfg(test)]
#[path = "telemetry_test.rs"]
mod telemetry_test;
