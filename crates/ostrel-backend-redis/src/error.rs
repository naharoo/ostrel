use std::fmt;

use ostrel_backend::BackendError;
use ostrel_backend::types::ExpiryKind;
use ostrel_proto::identifiers::ContractPackage;
use redis::{ErrorKind, RedisError, ServerErrorKind};

use crate::tls::CertificateProblem;

/// Why the Redis Backend failed; reported as the source of a [`BackendError::Internal`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RedisBackendError {
    #[error("the Redis backend does not implement {method} yet")]
    NotImplemented { method: &'static str },
    #[error("the Redis backend does not support {feature} yet")]
    Unsupported { feature: UnsupportedFeature },
    #[error("the stored backend layout {stored:?} is not a layout version")]
    LayoutUnreadable { stored: String },
    #[error("no migration leads from layout {from} to layout {to}")]
    NoMigrationPath { from: u32, to: u32 },
    #[error("Redis time {unix_micros} µs is outside the backend time range")]
    TimeOutOfRange { unix_micros: i64 },
    #[error("the `{script}` script replied {found} where the adapter expected {expected}")]
    UnexpectedReply {
        script: &'static str,
        expected: &'static str,
        found: String,
    },
    #[error("the contracts change sequence is exhausted")]
    SeqExhausted,
    #[error("the revision numbers of contract {package} are exhausted")]
    RevisionsExhausted { package: ContractPackage },
    #[error("the {kind} expiry entry {id:?} names no {kind} subject")]
    ExpiryIdUnreadable { kind: ExpiryKind, id: String },
}

/// What a call, dispatch or transition may ask for that the Redis Backend refuses rather than ignore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedFeature {
    Dedup,
    ExactQuotas,
    GroupMaxInFlight,
    Broadcast,
    UnassignedQueue,
    AvoidSession,
    Retries,
    Waiting,
    Streams,
    /// Sweeping revisions needs the registry's retention, which `sweep` is not given.
    RevisionRetention,
}

impl fmt::Display for UnsupportedFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Dedup => "deduplication",
            Self::ExactQuotas => "EXACT-mode quotas",
            Self::GroupMaxInFlight => "group_max_in_flight",
            Self::Broadcast => "Broadcast dispatch",
            Self::UnassignedQueue => "the unassigned queue",
            Self::AvoidSession => "avoid_session",
            Self::Retries => "retries and redelivery",
            Self::Waiting => "waiting for a live registration",
            Self::Streams => "streams",
            Self::RevisionRetention => "revision retention",
        })
    }
}

impl From<RedisBackendError> for BackendError {
    fn from(error: RedisBackendError) -> Self {
        Self::Internal {
            source: Box::new(error),
        }
    }
}

/// Why a node could not start on Redis.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("cannot connect to Redis")]
    Unreachable {
        #[source]
        source: RedisError,
    },
    #[error("Redis presented a TLS certificate the node rejects: {problem}")]
    ServerCertificateRejected {
        problem: CertificateProblem,
        #[source]
        source: RedisError,
    },
    #[error("the TLS handshake with Redis failed")]
    TlsHandshakeFailed {
        #[source]
        source: RedisError,
    },
    #[error(
        "Redis evicts keys under maxmemory-policy `{policy}`, which breaks Ostrel's state; set it to `noeviction`"
    )]
    EvictionPolicy { policy: String },
    #[error("cannot read Redis maxmemory-policy")]
    EvictionPolicyUnreadable {
        #[source]
        source: RedisError,
    },
    #[error("a startup command failed")]
    Command(#[from] BackendError),
    #[error("cannot load the `{script}` script into Redis")]
    ScriptLoad {
        script: &'static str,
        #[source]
        source: RedisError,
    },
}

/// Classifies a failed command by what it proves about execution. Only a refused connection or a server
/// that rejects commands before running them (a replica, a loading or failing-over primary) proves the
/// command had no effect. A lost connection or timeout after sending leaves the outcome unknown. An error
/// reply means the command ran and failed: a Lua script is not rolled back, so repeating it is unsafe.
pub(crate) fn command_failed(error: RedisError) -> BackendError {
    if error.is_connection_refusal() || was_rejected_before_running(&error) {
        BackendError::NotExecuted {
            source: Box::new(error),
        }
    } else if error.is_io_error() {
        BackendError::Ambiguous {
            source: Box::new(error),
        }
    } else {
        BackendError::Internal {
            source: Box::new(error),
        }
    }
}

/// No command is sent before a connection exists, so failing to get one proves nothing ran.
pub(crate) fn connection_unavailable(error: RedisError) -> BackendError {
    BackendError::NotExecuted {
        source: Box::new(error),
    }
}

fn was_rejected_before_running(error: &RedisError) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Server(
            ServerErrorKind::ReadOnly
                | ServerErrorKind::BusyLoading
                | ServerErrorKind::MasterDown
                | ServerErrorKind::TryAgain
        )
    )
}

#[cfg(test)]
#[path = "error_test.rs"]
mod error_test;
