//! The logs a node and every subcommand write.

use ostrel_config::{LogsConfig, ObservabilityConfig};
use ostrel_proto::identifiers::NodeId;
use tracing::Subscriber;
use tracing::subscriber::{NoSubscriber, SetGlobalDefaultError};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::{self, MakeWriter};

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

/// The logger of a node in the JSON format: one line per event, with the standard fields and, inside a
/// call, the call context.
pub fn json_subscriber<W>(
    _level: LevelFilter,
    _writer: W,
) -> impl Subscriber + Send + Sync + 'static
where
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    NoSubscriber::default()
}

/// Tells the logger this process installed which node it logs for and what its config says to leave out
/// of a line. Returns whether the logger is the JSON one: the text format, meant for a developer, has no
/// use for either.
pub fn announce_node(_node_id: NodeId, _logs: &LogsConfig) -> bool {
    unimplemented!()
}

/// Says in the log what the config asks for that this release does not do, so that nobody waits for it.
pub fn warn_about_unsupported(_observability: &ObservabilityConfig) {
    unimplemented!()
}

#[cfg(test)]
#[path = "telemetry_test.rs"]
mod telemetry_test;
