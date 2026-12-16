use async_trait::async_trait;
use ostrel_backend::types::WrappedDek;

use crate::{DekPlain, DekScope, RandomUnavailable};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    #[error("the master key {id} is not held")]
    UnknownMasterKey { id: String },
    #[error("the wrapped DEK {dek_id} does not unwrap")]
    UnwrapFailed { dek_id: String },
    #[error("the wrapped DEK {dek_id} is too short to hold a nonce and a tag")]
    MalformedWrap { dek_id: String },
    #[error("the wrapped DEK {dek_id} was wrapped by provider {found}, not this one")]
    WrongProvider { dek_id: String, found: i32 },
    #[error("the DEK cannot be wrapped")]
    WrapFailed,
    #[error(transparent)]
    Random(#[from] RandomUnavailable),
    /// The provider could not be reached or is throttling: the same request may succeed later.
    #[error("the key provider is unavailable: {reason}")]
    Unavailable { reason: String },
    /// The provider answered that it will not serve the request (a disabled key, access denied): asking again
    /// does not change the answer.
    #[error("the key provider refused: {reason}")]
    Refused { reason: String },
}

impl ProviderError {
    /// Whether the same request may succeed when it is sent again.
    pub const fn is_transient(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
    }
}

/// Makes DEKs and unwraps the ones it made. The Backend keeps what `new_dek` returns as wrapped; the plain
/// key only ever lives in memory.
#[async_trait]
pub trait KeyProvider: Send + Sync {
    /// The byte an envelope names this provider by.
    fn id(&self) -> u8;

    /// Generates a DEK for `scope` and wraps it. The wrapped DEK carries its id, its scope and what is needed
    /// to unwrap it; its creation and expiry times are the lifecycle's to set.
    async fn new_dek(&self, scope: &DekScope) -> Result<(DekPlain, WrappedDek), ProviderError>;

    async fn unwrap(&self, w: &WrappedDek) -> Result<DekPlain, ProviderError>;
}

#[cfg(test)]
#[path = "provider_test.rs"]
mod provider_test;
