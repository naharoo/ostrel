//! Payload envelope encryption and the key provider port with its providers.

mod dek;
mod envelope;

pub use dek::{DekPlain, RandomUnavailable};
pub use envelope::{Envelope, EnvelopeContext, EnvelopeError, ProviderId, Purpose, SealError, seal};
