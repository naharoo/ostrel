//! A payload seal over the static key provider and an in-memory DEK store, for the tests of the use cases that
//! seal and open a protected field.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_config::{CapsConfig, PayloadEncryptionConfig};
use ostrel_crypto::{
    DekManager, DekPlain, DekPolicy, DekScope, DekStore, KeyProvider, ProviderError,
    StaticKeyProvider,
};
use serde_json::json;

use crate::payload_seal::PayloadSeal;

#[derive(Default)]
pub(crate) struct MapStore {
    deks: Mutex<HashMap<String, WrappedDek>>,
}

impl MapStore {
    pub(crate) fn count(&self) -> usize {
        self.deks.lock().expect("not poisoned").len()
    }
}

#[async_trait]
impl DekStore for MapStore {
    async fn put_dek(&self, dek: WrappedDek) -> Result<(), BackendError> {
        self.deks
            .lock()
            .expect("not poisoned")
            .insert(dek.dek_id.clone(), dek);
        Ok(())
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>, BackendError> {
        Ok(self
            .deks
            .lock()
            .expect("not poisoned")
            .get(&id.to_string())
            .cloned())
    }
}

/// The static key provider, which answers each `new_dek` the test scripted a failure for with that failure first.
pub(crate) struct ScriptedProvider {
    inner: StaticKeyProvider,
    failures: Mutex<VecDeque<ProviderError>>,
    asked: Mutex<u32>,
}

impl ScriptedProvider {
    pub(crate) fn fail_next(&self, failures: impl IntoIterator<Item = ProviderError>) {
        self.failures.lock().expect("not poisoned").extend(failures);
    }

    /// How many DEKs the provider was asked for, failed or not.
    pub(crate) fn asked(&self) -> u32 {
        *self.asked.lock().expect("not poisoned")
    }
}

#[async_trait]
impl KeyProvider for ScriptedProvider {
    fn id(&self) -> u8 {
        self.inner.id()
    }

    async fn new_dek(&self, scope: &DekScope) -> Result<(DekPlain, WrappedDek), ProviderError> {
        *self.asked.lock().expect("not poisoned") += 1;
        if let Some(failure) = self.failures.lock().expect("not poisoned").pop_front() {
            return Err(failure);
        }
        self.inner.new_dek(scope).await
    }

    async fn unwrap(&self, wrapped: &WrappedDek) -> Result<DekPlain, ProviderError> {
        self.inner.unwrap(wrapped).await
    }
}

pub(crate) struct SealRig {
    pub(crate) seal: Arc<PayloadSeal>,
    pub(crate) store: Arc<MapStore>,
    pub(crate) provider: Arc<ScriptedProvider>,
}

pub(crate) fn seal_rig() -> SealRig {
    let document =
        json!({"keys": [{"id": "pk-1", "status": "active", "key": BASE64.encode([7u8; 32])}]});
    let provider = Arc::new(ScriptedProvider {
        inner: StaticKeyProvider::from_document(&document.to_string()).expect("a document"),
        failures: Mutex::default(),
        asked: Mutex::default(),
    });
    let store = Arc::new(MapStore::default());
    let policy =
        DekPolicy::from_config(&PayloadEncryptionConfig::default(), &CapsConfig::default())
            .expect("a policy");
    let manager = DekManager::new(
        Arc::clone(&provider) as Arc<dyn KeyProvider>,
        Arc::clone(&store) as Arc<dyn DekStore>,
        Arc::new(ManualClock::new(
            Ts::try_from(1_000_000_000_000_000).expect("a time"),
        )),
        policy,
        Arc::new(|_made| {}),
    )
    .expect("a manager");
    SealRig {
        seal: Arc::new(PayloadSeal::new(
            Arc::new(manager),
            StaticKeyProvider::GRANULARITY,
        )),
        store,
        provider,
    }
}
