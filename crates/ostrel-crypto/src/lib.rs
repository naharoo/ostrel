//! Payload envelope encryption and the key provider port with its providers.

mod dek;
mod envelope;
mod key_document;
mod provider;
mod scope;
mod static_provider;

pub use dek::{DekPlain, RandomUnavailable};
pub use envelope::{
    Envelope, EnvelopeContext, EnvelopeError, ProviderId, Purpose, SealError, seal,
};
pub use key_document::{KeyDocument, KeyDocumentError, MasterKey, MasterKeyStatus};
pub use provider::{KeyProvider, ProviderError};
pub use scope::DekScope;
pub use static_provider::StaticKeyProvider;
