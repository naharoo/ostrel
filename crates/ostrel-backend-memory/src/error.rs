use std::fmt;

use ostrel_backend::BackendError;

/// Why the in-memory Backend failed; reported as the source of a [`BackendError::Internal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MemoryBackendError {
    #[error("the memory backend does not implement {method} yet")]
    NotImplemented { method: &'static str },
    #[error("the memory backend does not support {feature} yet")]
    Unsupported { feature: UnsupportedFeature },
    #[error("the memory backend state may be inconsistent: a transition panicked while holding it")]
    StatePoisoned,
}

/// What a call, dispatch or transition may ask for that the in-memory Backend refuses rather than ignore.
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

impl From<MemoryBackendError> for BackendError {
    fn from(error: MemoryBackendError) -> Self {
        Self::Internal {
            source: Box::new(error),
        }
    }
}

#[cfg(test)]
#[path = "error_test.rs"]
mod error_test;
