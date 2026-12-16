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
use tokio::sync::oneshot;

use crate::payload_seal::PayloadSeal;

#[derive(Default)]
pub(crate) struct MapStore {
    deks: Mutex<HashMap<String, WrappedDek>>,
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
    unwrap_failures: Mutex<VecDeque<ProviderError>>,
    unwrap_holds: Mutex<VecDeque<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    asked: Mutex<u32>,
    unwrapped: Mutex<u32>,
}

impl ScriptedProvider {
    pub(crate) fn fail_next(&self, failures: impl IntoIterator<Item = ProviderError>) {
        self.failures.lock().expect("not poisoned").extend(failures);
    }

    /// Makes the next unwraps fail with `failures`, one each, before any succeeds.
    pub(crate) fn fail_next_unwraps(&self, failures: impl IntoIterator<Item = ProviderError>) {
        self.unwrap_failures
            .lock()
            .expect("not poisoned")
            .extend(failures);
    }

    /// Holds the next unwrap that no scripted failure answers: it signals on the returned `reached` and waits for
    /// `release` before it answers.
    pub(crate) fn hold_next_unwrap(&self) -> UnwrapHold {
        let (reached_tx, reached) = oneshot::channel();
        let (release, release_rx) = oneshot::channel();
        self.unwrap_holds
            .lock()
            .expect("not poisoned")
            .push_back((reached_tx, release_rx));
        UnwrapHold { reached, release }
    }

    /// How many DEKs the provider was asked for, failed or not.
    pub(crate) fn asked(&self) -> u32 {
        *self.asked.lock().expect("not poisoned")
    }

    /// How many wrapped DEKs the provider was asked to unwrap, failed or not.
    pub(crate) fn unwrapped(&self) -> u32 {
        *self.unwrapped.lock().expect("not poisoned")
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
        *self.unwrapped.lock().expect("not poisoned") += 1;
        if let Some(failure) = self
            .unwrap_failures
            .lock()
            .expect("not poisoned")
            .pop_front()
        {
            return Err(failure);
        }
        let hold = self.unwrap_holds.lock().expect("not poisoned").pop_front();
        if let Some((reached, release)) = hold {
            let _signalled: Result<(), ()> = reached.send(());
            let _released: Result<(), oneshot::error::RecvError> = release.await;
        }
        self.inner.unwrap(wrapped).await
    }
}

/// The two ends of a held unwrap: `reached` fires when the provider is asked, and the unwrap answers once
/// `release` is sent.
pub(crate) struct UnwrapHold {
    pub(crate) reached: oneshot::Receiver<()>,
    pub(crate) release: oneshot::Sender<()>,
}

pub(crate) struct SealRig {
    pub(crate) seal: Arc<PayloadSeal>,
    pub(crate) provider: Arc<ScriptedProvider>,
    store: Arc<MapStore>,
}

pub(crate) fn seal_rig() -> SealRig {
    rig_over(Arc::new(MapStore::default()))
}

/// Another node's seal over the DEKs `of` stored: the same master key and store, and no plaintext DEK held yet,
/// with a provider of its own whose failures a test scripts.
pub(crate) fn reading_rig(of: &SealRig) -> SealRig {
    rig_over(Arc::clone(&of.store))
}

fn rig_over(store: Arc<MapStore>) -> SealRig {
    let document =
        json!({"keys": [{"id": "pk-1", "status": "active", "key": BASE64.encode([7u8; 32])}]});
    let provider = Arc::new(ScriptedProvider {
        inner: StaticKeyProvider::from_document(&document.to_string()).expect("a document"),
        failures: Mutex::default(),
        unwrap_failures: Mutex::default(),
        unwrap_holds: Mutex::default(),
        asked: Mutex::default(),
        unwrapped: Mutex::default(),
    });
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
        provider,
        store,
    }
}
