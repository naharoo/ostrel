//! A Postgres implementation of the Backend port.

mod admission;
mod attempt_progress;
mod audit;
mod backend;
mod call_record;
mod cancellation;
mod claiming;
mod coalesce;
mod completion;
mod connection;
mod continuation;
mod contracts;
mod counts;
mod deks;
mod dispatch_claiming;
mod dispatching;
mod error;
mod expiring;
mod functions;
mod hub;
mod layout;
mod listening;
mod listing;
mod membership;
mod migrations;
mod moved;
mod nodes;
mod notices;
mod outcomes;
mod resolution;
mod results;
mod sampler;
mod schema;
mod settings;
mod streams;
#[cfg(test)]
mod test_server;
#[cfg(test)]
mod test_support;
mod time;
mod tls;
mod ttl;
mod waiting;

pub use backend::PostgresBackend;

/// Whether this build of the crate has `test-clock` on, which a shipped binary never has.
pub const COMPILED_WITH_TEST_CLOCK: bool = cfg!(feature = "test-clock");
pub use error::{ConnectError, PostgresBackendError};
pub use schema::{SchemaName, SchemaNameError};
pub use settings::{PostgresSettings, SettingsError};
#[cfg(feature = "test-clock")]
pub use time::{install_process_clock, remove_process_clock};
pub use tls::{CertificateProblem, InvalidPem, PostgresTls, ServerCheck, Transport};
