/// The underlying cause an adapter reports, such as a connection or protocol error.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub type Result<T, E = BackendError> = std::result::Result<T, E>;

/// Why a Backend method failed. Outcomes the spec defines as results (`SeqMismatch`, `Throttled`, `Stale`, …)
/// are never errors.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// The adapter can prove the operation had no effect, e.g. there was no connection or the command was never
    /// written to the socket.
    #[error("backend operation not executed")]
    NotExecuted {
        #[source]
        source: BoxError,
    },
    /// A timeout or connection loss after sending: the operation may or may not have executed.
    #[error("backend operation outcome unknown")]
    Ambiguous {
        #[source]
        source: BoxError,
    },
    #[error("backend conflict: {detail}")]
    Conflict { detail: String },
    #[error("backend rejected the request as invalid: {detail}")]
    Invalid { detail: String },
    #[error("backend internal error")]
    Internal {
        #[source]
        source: BoxError,
    },
}

impl BackendError {
    /// Whether a node retries the method with the same identifiers (`call_id`, `claim_id`, attempt refs). Every
    /// mutating method is idempotent, so both an unexecuted and an ambiguous operation are safe to repeat.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::NotExecuted { .. } | Self::Ambiguous { .. } => true,
            Self::Conflict { .. } | Self::Invalid { .. } | Self::Internal { .. } => false,
        }
    }

    /// Whether the adapter proved the operation had no effect. Only then may a failed `admit` end the call
    /// `UNAVAILABLE`; any other failure ends it `INTERNAL/BACKEND_AMBIGUOUS`.
    pub fn proves_not_executed(&self) -> bool {
        match self {
            Self::NotExecuted { .. } => true,
            Self::Ambiguous { .. }
            | Self::Conflict { .. }
            | Self::Invalid { .. }
            | Self::Internal { .. } => false,
        }
    }
}

#[cfg(test)]
#[path = "error_test.rs"]
mod error_test;
