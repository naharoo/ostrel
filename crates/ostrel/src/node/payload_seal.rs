//! The payload seal of a node, built from the key provider the config names.

use std::sync::Arc;

use async_trait::async_trait;
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{Backend, BackendError, Clock, Sleep};
use ostrel_config::{
    ClusterConfig, DekScope as Granularity, KeyProviderKind, SecretResolutionError, SecretSource,
};
use ostrel_core::audit::{AuditEntry, AuditLog};
use ostrel_core::metrics::Metrics;
use ostrel_core::node_clock::NodeClock;
use ostrel_core::payload_seal::PayloadSeal;
#[cfg(feature = "aws-kms")]
use ostrel_crypto::{AwsKmsKeyProvider, AwsKmsSettings, KmsRequestSink};
use ostrel_crypto::{
    DekCreated, DekCreatedSink, DekError, DekManager, DekPolicy, DekPolicyError, DekStore,
    KeyDocumentError, KeyProvider, RevalidatedScopes, StaticKeyProvider,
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
    #[cfg(not(feature = "aws-kms"))]
    #[error(
        "crypto.payload_encryption.provider is aws-kms, which needs a binary built with the aws-kms feature"
    )]
    AwsKmsNotBuilt,
    #[cfg(feature = "aws-kms")]
    #[error("crypto.payload_encryption.provider is aws-kms but there is no aws_kms section")]
    AwsKmsSectionMissing,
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

/// What a provider hands the seal: the provider, the scope its DEKs serve, and which scopes it checks DEKs of
/// with the provider.
type Chosen = (Arc<dyn KeyProvider>, Granularity, Option<RevalidatedScopes>);

#[cfg(feature = "aws-kms")]
fn kms_request_sink(metrics: Arc<Metrics>) -> KmsRequestSink {
    Arc::new(move |request| {
        metrics.kms_requested(request.operation.label(), request.outcome.label());
    })
}

#[cfg(feature = "aws-kms")]
async fn aws_kms(
    config: &ClusterConfig,
    metrics: &Arc<Metrics>,
) -> Result<Chosen, PayloadSealUnavailable> {
    let section = config
        .crypto
        .payload_encryption
        .aws_kms
        .as_ref()
        .ok_or(PayloadSealUnavailable::AwsKmsSectionMissing)?;
    let settings = AwsKmsSettings {
        cluster: config.cluster.name.clone(),
        key_id: section.key_id.clone(),
        tenant_keys: section.tenant_keys.clone(),
    };
    let keyed = settings.clone();
    // The SDK's TLS runs on aws-lc-rs, so rustls holds two providers and would refuse to pick one for code that
    // asks for the process default; the node's own TLS names ring.
    let _present_or_installed = rustls::crypto::ring::default_provider().install_default();
    let provider = AwsKmsKeyProvider::from_default_chain(
        section.region.clone(),
        settings,
        kms_request_sink(Arc::clone(metrics)),
    )
    .await;
    Ok((
        Arc::new(provider),
        section.dek_scope,
        Some(Arc::new(move |scope| keyed.is_tenant_keyed(scope))),
    ))
}

/// The seal of a node: none without a provider, else DEKs kept in the Backend, timed by Backend time, and each
/// created one audited.
#[cfg_attr(
    not(feature = "aws-kms"),
    expect(
        unused_variables,
        reason = "only the aws-kms provider counts the requests it sends"
    )
)]
pub(super) async fn payload_seal(
    config: &ClusterConfig,
    secrets: &SecretSource<'_>,
    backend: &'static dyn Backend,
    clock: &'static NodeClock,
    audit: Arc<AuditLog>,
    metrics: &Arc<Metrics>,
) -> Result<PayloadSeal, PayloadSealUnavailable> {
    let encryption = &config.crypto.payload_encryption;
    let (provider, granularity, revalidated): Chosen = match encryption.provider {
        KeyProviderKind::None => return Ok(PayloadSeal::disabled()),
        KeyProviderKind::Static => {
            let keys = config
                .crypto
                .payload_encryption
                .static_keys
                .as_ref()
                .ok_or(PayloadSealUnavailable::StaticSectionMissing)?;
            let value = keys.keys.resolve(secrets)?;
            let text = value
                .expose_str()
                .map_err(|_not_utf8| PayloadSealUnavailable::KeysNotText)?;
            (
                Arc::new(StaticKeyProvider::from_document(text)?),
                StaticKeyProvider::GRANULARITY,
                None,
            )
        }
        KeyProviderKind::AwsKms => {
            #[cfg(feature = "aws-kms")]
            {
                aws_kms(config, metrics).await?
            }
            #[cfg(not(feature = "aws-kms"))]
            {
                return Err(PayloadSealUnavailable::AwsKmsNotBuilt);
            }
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
    let manager = match revalidated {
        Some(scopes) => manager.with_revalidation(scopes),
        None => manager,
    };
    Ok(PayloadSeal::new(Arc::new(manager), granularity))
}

#[cfg(test)]
#[path = "payload_seal_test.rs"]
mod payload_seal_test;
