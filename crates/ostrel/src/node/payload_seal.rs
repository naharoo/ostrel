//! The payload seal of a node, built from the key provider the config names.

use std::sync::Arc;

use async_trait::async_trait;
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{Backend, BackendError, Clock, Sleep};
use ostrel_config::{ClusterConfig, KeyProviderKind, SecretResolutionError, SecretSource};
use ostrel_core::audit::{AuditEntry, AuditLog};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::payload_seal::PayloadSeal;
use ostrel_crypto::{
    DekCreated, DekCreatedSink, DekError, DekManager, DekPolicy, DekPolicyError, DekStore,
    KeyDocumentError, KeyProvider, StaticKeyProvider,
};

#[derive(Debug, thiserror::Error)]
pub enum PayloadSealUnavailable {
    #[error("crypto.payload_encryption.static.keys: {0}")]
    Keys(#[from] SecretResolutionError),
    #[error("crypto.payload_encryption.static.keys is not UTF-8")]
    KeysNotText,
    #[error("crypto.payload_encryption.static.keys: {0}")]
    KeyDocument(#[from] KeyDocumentError),
    #[error("crypto.payload_encryption.provider is static but there is no static section")]
    StaticSectionMissing,
    #[error("crypto.payload_encryption.provider is {provider}, which this node cannot serve yet")]
    ProviderNotServed { provider: KeyProviderKind },
    #[error("{0}")]
    Policy(#[from] DekPolicyError),
    #[error("{0}")]
    Manager(#[from] DekError),
}

/// Where the node's DEKs are kept: the Backend it runs on.
struct BackendDeks(&'static dyn Backend);

#[async_trait]
impl DekStore for BackendDeks {
    async fn put_dek(&self, dek: WrappedDek) -> Result<(), BackendError> {
        self.0.put_dek(dek).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>, BackendError> {
        self.0.dek(id).await
    }
}

/// Backend time, which is what a DEK's creation and expiry are kept in.
struct BackendTime(&'static NodeClock);

impl Clock for BackendTime {
    fn now(&self) -> Ts {
        self.0
            .backend_now()
            .unwrap_or_else(|_out_of_range| self.0.local_now())
    }

    fn sleep_until(&self, until: Ts) -> Sleep<'_> {
        self.0.local().sleep_until(until)
    }
}

/// The seal of a node: none without a provider, else DEKs kept in the Backend, timed by Backend time, and each
/// created one audited.
pub(super) fn payload_seal(
    config: &ClusterConfig,
    secrets: &SecretSource<'_>,
    backend: &'static dyn Backend,
    clock: &'static NodeClock,
    audit: Arc<AuditLog>,
) -> Result<PayloadSeal, PayloadSealUnavailable> {
    let encryption = &config.crypto.payload_encryption;
    let provider: Arc<dyn KeyProvider> = match encryption.provider {
        KeyProviderKind::None => return Ok(PayloadSeal::disabled()),
        KeyProviderKind::Static => {
            let keys = encryption
                .static_keys
                .as_ref()
                .ok_or(PayloadSealUnavailable::StaticSectionMissing)?;
            let value = keys.keys.resolve(secrets)?;
            let text = value
                .expose_str()
                .map_err(|_not_utf8| PayloadSealUnavailable::KeysNotText)?;
            Arc::new(StaticKeyProvider::from_document(text)?)
        }
        provider @ KeyProviderKind::AwsKms => {
            return Err(PayloadSealUnavailable::ProviderNotServed { provider });
        }
    };
    let sink: DekCreatedSink = Arc::new(move |made: DekCreated| {
        audit.record(AuditEntry::dek_created(
            &made.dek_id,
            made.scope.tenant(),
            made.scope.op(),
        ));
    });
    let manager = DekManager::new(
        provider,
        Arc::new(BackendDeks(backend)),
        Arc::new(BackendTime(clock)),
        DekPolicy::from_config(encryption, &config.caps)?,
        sink,
    )?;
    Ok(PayloadSeal::new(
        Arc::new(manager),
        StaticKeyProvider::GRANULARITY,
    ))
}

#[cfg(test)]
#[path = "payload_seal_test.rs"]
mod payload_seal_test;
