//! The one place the core envelopes the user data it hands to the Backend, and opens it again.

use std::sync::{Arc, OnceLock};

use bytes::Bytes;
use ostrel_config::DekScope as Granularity;
use ostrel_crypto::{
    DekError, DekManager, DekScope, Envelope, EnvelopeContext, EnvelopeError, Purpose, SealError,
    seal,
};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

/// Where a payload belongs: the call, op, tenant and purpose its envelope is bound to, and the stream item's
/// sequence (0 for anything else).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place<'a> {
    pub call_id: &'a str,
    pub op_id: &'a str,
    pub tenant: &'a str,
    pub purpose: Purpose,
    pub seq: u64,
}

/// Why a payload could not be sealed or opened.
#[derive(Debug, thiserror::Error)]
pub enum SealFailure {
    /// The DEK could not be had. `transient` says that asking again may help.
    #[error("the key for a payload is unavailable: {source}")]
    KeyUnavailable {
        transient: bool,
        #[source]
        source: DekError,
    },
    /// What the Backend holds is no envelope for this place.
    #[error("a stored payload is not a valid envelope for its place: {0}")]
    Corrupt(#[from] EnvelopeError),
    #[error("a payload could not be enveloped: {0}")]
    Cipher(#[from] SealError),
}

impl SealFailure {
    /// Whether asking for the key again may succeed.
    pub const fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::KeyUnavailable {
                transient: true,
                ..
            }
        )
    }
}

impl PartialEq for SealFailure {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::KeyUnavailable { transient, source },
                Self::KeyUnavailable {
                    transient: other_transient,
                    source: other_source,
                },
            ) => transient == other_transient && source.to_string() == other_source.to_string(),
            (Self::Corrupt(found), Self::Corrupt(other)) => found == other,
            (Self::Cipher(found), Self::Cipher(other)) => found == other,
            _ => false,
        }
    }
}

impl From<DekError> for SealFailure {
    fn from(source: DekError) -> Self {
        Self::KeyUnavailable {
            transient: source.is_transient(),
            source,
        }
    }
}

/// Whether the record of a call of this exchange pattern holds the request, as against item 1 of a stream, which
/// the call keeps in its channel.
pub(crate) const fn carries_request(exchange_pattern: ExchangePattern) -> bool {
    match exchange_pattern {
        ExchangePattern::StreamRequest | ExchangePattern::Channel => false,
        ExchangePattern::Unspecified
        | ExchangePattern::RequestResponse
        | ExchangePattern::RequestStream => true,
    }
}

/// The seal of a node, which the composition root sets once the Backend it is built over exists, for the parts
/// of the node that are built before it. Until it is set nothing can be opened.
#[derive(Debug, Clone, Default)]
pub struct LateSeal(Arc<OnceLock<Arc<PayloadSeal>>>);

impl LateSeal {
    /// Sets the seal. The first one set is the one kept.
    pub fn set(&self, seal: Arc<PayloadSeal>) {
        drop(self.0.set(seal));
    }

    pub fn get(&self) -> Option<Arc<PayloadSeal>> {
        self.0.get().cloned()
    }
}

struct Active {
    manager: Arc<DekManager>,
    granularity: Granularity,
}

/// Envelopes the protected fields of a call before they reach the Backend and opens them after they leave it.
/// The Backend only ever holds envelopes and never learns a key. Without a key provider it passes every
/// payload through unchanged.
pub struct PayloadSeal {
    active: Option<Active>,
}

impl std::fmt::Debug for PayloadSeal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PayloadSeal")
            .field("enabled", &self.is_enabled())
            .finish()
    }
}

impl PayloadSeal {
    pub const fn disabled() -> Self {
        Self { active: None }
    }

    pub const fn new(manager: Arc<DekManager>, granularity: Granularity) -> Self {
        Self {
            active: Some(Active {
                manager,
                granularity,
            }),
        }
    }

    pub const fn is_enabled(&self) -> bool {
        self.active.is_some()
    }

    /// The scope a DEK serves, or `None` without a provider.
    pub const fn granularity(&self) -> Option<Granularity> {
        match &self.active {
            Some(active) => Some(active.granularity),
            None => None,
        }
    }

    /// Whether a payload of `purpose` is enveloped for an op whose effective `encrypt_payloads` is
    /// `encrypt_payloads`: with a provider the forwarded token always, the rest when the op asks.
    pub const fn seals(&self, purpose: Purpose, encrypt_payloads: bool) -> bool {
        self.is_enabled() && (encrypt_payloads || matches!(purpose, Purpose::Token))
    }

    pub async fn seal(
        &self,
        encrypt_payloads: bool,
        place: &Place<'_>,
        plaintext: Bytes,
    ) -> Result<Bytes, SealFailure> {
        let Some(active) = self
            .active
            .as_ref()
            .filter(|_| self.seals(place.purpose, encrypt_payloads))
        else {
            return Ok(plaintext);
        };
        let scope = DekScope::of(active.granularity, place.tenant, place.op_id);
        let dek = active.manager.sealing_key(&scope).await?;
        let sealed = seal(
            &dek.key,
            dek.provider,
            &dek.dek_id,
            &context(place),
            &plaintext,
        )?;
        Ok(Bytes::from(sealed))
    }

    pub async fn open(
        &self,
        encrypt_payloads: bool,
        place: &Place<'_>,
        stored: Bytes,
    ) -> Result<Bytes, SealFailure> {
        let Some(active) = self
            .active
            .as_ref()
            .filter(|_| self.seals(place.purpose, encrypt_payloads))
        else {
            return Ok(stored);
        };
        let envelope = Envelope::parse(&stored)?;
        let key = active.manager.opening_key(envelope.dek_id()).await?;
        Ok(Bytes::from(envelope.open(&key, &context(place))?))
    }
}

fn context<'a>(place: &Place<'a>) -> EnvelopeContext<'a> {
    EnvelopeContext {
        call_id: place.call_id,
        op_id: place.op_id,
        purpose: place.purpose,
        seq: place.seq,
    }
}

#[cfg(test)]
#[path = "payload_seal_test.rs"]
mod payload_seal_test;
