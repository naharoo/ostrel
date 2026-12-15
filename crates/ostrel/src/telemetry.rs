//! The logs a node and every subcommand write.

use ostrel_config::{LogsConfig, ObservabilityConfig};
use ostrel_proto::identifiers::{NodeId, OpId};
use tracing::Subscriber;
use tracing::subscriber::SetGlobalDefaultError;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::layer::SubscriberExt as _;

use self::json_lines::{JsonLines, Naming};
use crate::cli::{LogFormat, LogLevel};

mod json_lines;
pub mod node_spans;
pub mod otlp;
pub mod span_export;

/// Installs the logger for this process, in the format and at the level the command line asks for.
///
/// It is installed before the config is read, so that the abort of a node whose config is broken is logged
/// like everything else it would have logged.
pub fn install(format: LogFormat, level: LogLevel) -> Result<(), SetGlobalDefaultError> {
    match format {
        LogFormat::Json => tracing::subscriber::set_global_default(json_subscriber(
            level.filter(),
            std::io::stdout,
        )),
        LogFormat::Text => tracing::subscriber::set_global_default(
            fmt::Subscriber::builder()
                .with_max_level(level.filter())
                .finish(),
        ),
    }
}

/// The logger of a node in the JSON format: one line per event, with the standard fields and, inside a
/// call, the call context.
pub fn json_subscriber<W>(level: LevelFilter, writer: W) -> impl Subscriber + Send + Sync + 'static
where
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    let naming = Naming::default();
    tracing_subscriber::registry()
        .with(naming.clone())
        .with(JsonLines::new(writer, naming))
        .with(level)
}

/// Tells the logger this process installed which node it logs for and what its config says to leave out
/// of a line. Returns whether the logger is the JSON one: the text format, meant for a developer, has no
/// use for either.
pub fn announce_node(node_id: NodeId, logs: &LogsConfig) -> bool {
    tracing::dispatcher::get_default(|dispatch| {
        dispatch
            .downcast_ref::<Naming>()
            .map(|naming| naming.announce(node_id, logs))
            .is_some()
    })
}

/// Says in the log what the config asks for that this release does not do, so that nobody waits for it.
pub fn warn_about_unsupported(observability: &ObservabilityConfig) {
    if observability.otlp.is_some() {
        tracing::warn!(
            "observability.otlp is configured, and this release exports no spans: nothing is sent to its endpoint"
        );
    }
    if observability.metrics.exemplars {
        tracing::warn!(
            "observability.metrics.exemplars is on, and this release attaches no exemplars to its metrics"
        );
    }
}

/// Says in the log, once for each op, that the user token it forwards is kept unencrypted in the Backend until
/// the call ends, because the cluster has no payload encryption provider.
pub fn warn_about_unencrypted_token_forwarding(ops: &[OpId]) {
    for op in ops {
        tracing::warn!(
            %op,
            "this op forwards the user token of each call and the cluster has no crypto.payload_encryption provider, so the token is kept unencrypted in the Backend until the call ends"
        );
    }
}

#[cfg(test)]
#[path = "telemetry_test.rs"]
mod telemetry_test;
