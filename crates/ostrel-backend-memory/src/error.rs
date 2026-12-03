use ostrel_backend::BackendError;
pub use ostrel_backend::types::UnsupportedFeature;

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
