use std::error::Error;
use std::io;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::ExpiryKind;
use ostrel_gateway_proto::identifiers::ContractPackage;

use crate::tls::{CertificateProblem, certificate_problem};

/// Why the Postgres Backend failed; reported as the source of a [`BackendError::Internal`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PostgresBackendError {
    #[error("the stored backend layout {stored:?} is not a layout version")]
    LayoutUnreadable { stored: String },
    #[error("no migration leads from layout {from} to layout {to}")]
    NoMigrationPath { from: u32, to: u32 },
    #[error("Postgres answered {statement} with something other than {expected}")]
    UnexpectedReply {
        statement: &'static str,
        expected: &'static str,
    },
    #[error("Postgres time {unix_micros} µs is outside the backend time range")]
    TimeOutOfRange { unix_micros: i64 },
    #[error("the {kind} expiry entry {id:?} names no subject a {kind} entry is about")]
    ExpiryIdUnreadable { kind: ExpiryKind, id: String },
    #[error("the contracts change sequence is exhausted")]
    SeqExhausted,
    #[error("the revision numbers of contract {package} are exhausted")]
    RevisionsExhausted { package: ContractPackage },
    #[error("a command to Postgres answered nothing within {within:?}")]
    CommandUnanswered { within: Duration },
}

impl From<PostgresBackendError> for BackendError {
    fn from(error: PostgresBackendError) -> Self {
        Self::Internal {
            source: Box::new(error),
        }
    }
}

/// Why a node could not start on Postgres.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("cannot connect to Postgres: {source}")]
    Unreachable {
        #[source]
        source: tokio_postgres::Error,
    },
    #[error("Postgres presented a TLS certificate the node rejects: {problem}")]
    ServerCertificateRejected {
        problem: CertificateProblem,
        #[source]
        source: tokio_postgres::Error,
    },
    #[error("the TLS handshake with Postgres failed")]
    TlsHandshakeFailed {
        #[source]
        source: tokio_postgres::Error,
    },
    #[error("cannot get a connection to Postgres")]
    Pool {
        #[source]
        source: deadpool_postgres::PoolError,
    },
    #[error(
        "a connection to Postgres answered nothing within {within:?}; check that backend.postgres.url reaches a server that answers"
    )]
    CommandUnanswered { within: Duration },
    #[error("Postgres {found} is older than the Postgres {required} this node needs")]
    ServerTooOld { found: String, required: u32 },
    #[error("Postgres reported the version {reported:?}, which is not a version number")]
    VersionUnreadable { reported: String },
    #[error("a startup command failed")]
    Command(#[from] BackendError),
    #[error("a connection cannot listen for notices: {source}")]
    Listen {
        #[source]
        source: tokio_postgres::Error,
    },
    #[error(
        "a notice sent on a Postgres connection did not arrive on a connection that listens within {within:?}; LISTEN does not work through a transaction pooler or on another database: set backend.postgres.notifications.enabled to false, or give backend.postgres.notifications.url a URL that reaches the server directly"
    )]
    NoticeNotReceived { within: Duration },
    #[error(
        "a connection that listens for notices answered nothing within {within:?}; check that backend.postgres.notifications.url reaches the server directly, or set backend.postgres.notifications.enabled to false"
    )]
    ListenUnanswered { within: Duration },
    #[error("a connection that listens for notices ended before the start finished")]
    ListenEnded,
}

/// What a failed command proves about its execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    NotExecuted,
    Ambiguous,
    Internal,
}

/// A transaction that a serialization failure or a deadlock rolled back, one a timeout or a lock timeout
/// cancelled, and one the server refused before running it (a standby, a server not yet accepting commands or
/// out of connections) left nothing written. A connection the server ended, or one that could not be kept, leaves
/// the outcome unknown, as a lost connection does. Any other error the
/// server reports means the statement ran and failed.
pub(crate) fn class_of(sqlstate: Option<&str>, connection_lost: bool) -> Class {
    match sqlstate {
        Some("40001" | "40P01" | "57014" | "55P03" | "53300" | "25006" | "57P03") => {
            Class::NotExecuted
        }
        Some(code) if matches!(code, "57P01" | "57P02") || code.starts_with("08") => {
            Class::Ambiguous
        }
        None if connection_lost => Class::Ambiguous,
        Some(_) | None => Class::Internal,
    }
}

/// Classifies a failed command by what it proves about execution.
pub(crate) fn command_failed(error: tokio_postgres::Error) -> BackendError {
    let class = class_of_failure(&error);
    backend_error(error, class)
}

/// Classifies a command that failed before any statement that changes data was sent: whatever happened to the
/// connection, nothing was written, so a lost connection is not `Ambiguous`.
pub(crate) fn failed_before_any_write(error: tokio_postgres::Error) -> BackendError {
    let class = match class_of_failure(&error) {
        Class::Ambiguous => Class::NotExecuted,
        known @ (Class::NotExecuted | Class::Internal) => known,
    };
    backend_error(error, class)
}

fn class_of_failure(error: &tokio_postgres::Error) -> Class {
    class_of(
        error.code().map(tokio_postgres::error::SqlState::code),
        error.is_closed() || caused_by_io(error),
    )
}

fn backend_error(error: tokio_postgres::Error, class: Class) -> BackendError {
    let source = Box::new(error);
    match class {
        Class::NotExecuted => BackendError::NotExecuted { source },
        Class::Ambiguous => BackendError::Ambiguous { source },
        Class::Internal => BackendError::Internal { source },
    }
}

/// A command that answered nothing within `within`, after it was sent: it may have run.
pub(crate) fn unanswered_after_send(within: Duration) -> BackendError {
    BackendError::Ambiguous {
        source: Box::new(PostgresBackendError::CommandUnanswered { within }),
    }
}

/// A command that answered nothing within `within`, and that changes nothing whatever it reached.
pub(crate) fn unanswered_before_any_write(within: Duration) -> BackendError {
    BackendError::NotExecuted {
        source: Box::new(PostgresBackendError::CommandUnanswered { within }),
    }
}

/// No command is sent before a connection exists, so failing to get one proves nothing ran.
pub(crate) fn connection_unavailable(error: deadpool_postgres::PoolError) -> BackendError {
    BackendError::NotExecuted {
        source: Box::new(error),
    }
}

fn caused_by_io(error: &(dyn Error + 'static)) -> bool {
    let mut current = error.source();
    while let Some(cause) = current {
        if cause.is::<io::Error>() {
            return true;
        }
        current = cause.source();
    }
    false
}

/// Classifies a failed connect: a certificate rustls rejected, another TLS failure, or a Postgres that cannot
/// be reached at all.
pub(crate) fn connect_error(error: tokio_postgres::Error) -> ConnectError {
    match tls_failure(&error).map(certificate_problem) {
        Some(Some(problem)) => ConnectError::ServerCertificateRejected {
            problem,
            source: error,
        },
        Some(None) => ConnectError::TlsHandshakeFailed { source: error },
        None => ConnectError::Unreachable { source: error },
    }
}

/// `io::Error` hides the rustls error from `source()`, so it is found by looking inside each layer.
fn tls_failure<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a rustls::Error> {
    let mut current = error.source();
    while let Some(cause) = current {
        if let Some(found) = cause.downcast_ref::<rustls::Error>() {
            return Some(found);
        }
        if let Some(found) = cause
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        {
            return Some(found);
        }
        current = cause.source();
    }
    None
}

#[cfg(test)]
#[path = "error_test.rs"]
mod error_test;
