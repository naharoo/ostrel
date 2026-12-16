//! A payload seal over the static key provider and an in-memory DEK store, for the tests of the use cases that
//! seal and open a protected field.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_config::{CapsConfig, PayloadEncryptionConfig};
use ostrel_crypto::{DekManager, DekPolicy, DekStore, StaticKeyProvider};
use serde_json::json;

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

pub(crate) struct SealRig {
    pub(crate) seal: Arc<PayloadSeal>,
}

pub(crate) fn seal_rig() -> SealRig {
    let document =
        json!({"keys": [{"id": "pk-1", "status": "active", "key": BASE64.encode([7u8; 32])}]});
    let provider = Arc::new(
        StaticKeyProvider::from_document(&document.to_string()).expect("a document"),
    );
    let store = Arc::new(MapStore::default());
    let policy =
        DekPolicy::from_config(&PayloadEncryptionConfig::default(), &CapsConfig::default())
            .expect("a policy");
    let manager = DekManager::new(
        provider,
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
    }
}
