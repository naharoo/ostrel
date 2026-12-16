use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_config::{CapsConfig, PayloadEncryptionConfig};
use ostrel_crypto::{
    DekManager, DekPolicy, DekStore, Envelope, EnvelopeError, Purpose, StaticKeyProvider,
};
use serde_json::json;

use super::*;

const PLAINTEXT: &[u8] = b"the marker of a protected field";

#[derive(Default)]
struct MapStore {
    deks: Mutex<HashMap<String, WrappedDek>>,
    unreachable: Mutex<bool>,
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
        if *self.unreachable.lock().expect("not poisoned") {
            return Err(BackendError::NotExecuted {
                source: "no connection".into(),
            });
        }
        Ok(self
            .deks
            .lock()
            .expect("not poisoned")
            .get(&id.to_string())
            .cloned())
    }
}

struct Rig {
    seal: PayloadSeal,
    store: Arc<MapStore>,
    created: Arc<Mutex<Vec<String>>>,
}

fn rig() -> Rig {
    let document =
        json!({"keys": [{"id": "pk-1", "status": "active", "key": BASE64.encode([7u8; 32])}]});
    let provider =
        Arc::new(StaticKeyProvider::from_document(&document.to_string()).expect("a document"));
    let store = Arc::new(MapStore::default());
    let created = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&created);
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
        Arc::new(move |made| sink.lock().expect("not poisoned").push(made.dek_id)),
    )
    .expect("a manager");
    Rig {
        seal: PayloadSeal::new(Arc::new(manager), StaticKeyProvider::GRANULARITY),
        store,
        created,
    }
}

fn place(purpose: Purpose) -> Place<'static> {
    Place {
        call_id: "c_1",
        op_id: "acme.orders.v1/Create",
        tenant: "acme",
        purpose,
        seq: 0,
    }
}

#[test]
fn without_a_provider_nothing_is_sealed_whatever_the_op_asks() {
    let seal = PayloadSeal::disabled();
    assert!(!seal.is_enabled());
    for purpose in Purpose::ALL {
        assert!(!seal.seals(purpose, true), "{purpose:?}");
        assert!(!seal.seals(purpose, false), "{purpose:?}");
    }
}

#[tokio::test]
async fn without_a_provider_the_bytes_flow_unchanged_both_ways() {
    let seal = PayloadSeal::disabled();
    let plain = Bytes::from_static(PLAINTEXT);
    let stored = seal
        .seal(true, &place(Purpose::Request), plain.clone())
        .await
        .expect("passes through");
    assert_eq!(stored, plain);
    let opened = seal
        .open(true, &place(Purpose::Request), stored)
        .await
        .expect("passes through");
    assert_eq!(opened, plain);
}

#[test]
fn with_a_provider_the_token_is_sealed_whatever_the_op_asks_and_the_rest_only_when_it_asks() {
    let seal = rig().seal;
    assert!(seal.is_enabled());
    assert!(seal.seals(Purpose::Token, false));
    assert!(seal.seals(Purpose::Token, true));
    for purpose in Purpose::ALL.into_iter().filter(|p| *p != Purpose::Token) {
        assert!(
            !seal.seals(purpose, false),
            "{purpose:?} without encrypt_payloads"
        );
        assert!(
            seal.seals(purpose, true),
            "{purpose:?} with encrypt_payloads"
        );
    }
}

#[tokio::test]
async fn a_sealed_payload_is_an_envelope_that_does_not_hold_the_plaintext_and_opens_in_its_place() {
    let rig = rig();
    let stored = rig
        .seal
        .seal(
            true,
            &place(Purpose::Request),
            Bytes::from_static(PLAINTEXT),
        )
        .await
        .expect("sealed");
    assert!(!stored.windows(PLAINTEXT.len()).any(|w| w == PLAINTEXT));
    let envelope = Envelope::parse(&stored).expect("an envelope");
    assert_eq!(
        rig.created.lock().expect("not poisoned").as_slice(),
        [envelope.dek_id().to_owned()]
    );
    let opened = rig
        .seal
        .open(true, &place(Purpose::Request), stored)
        .await
        .expect("opens");
    assert_eq!(opened, Bytes::from_static(PLAINTEXT));
}

#[tokio::test]
async fn a_payload_that_the_op_does_not_encrypt_is_stored_as_it_is_even_with_a_provider() {
    let rig = rig();
    let plain = Bytes::from_static(PLAINTEXT);
    let stored = rig
        .seal
        .seal(false, &place(Purpose::Request), plain.clone())
        .await
        .expect("passes");
    assert_eq!(stored, plain);
    assert!(rig.created.lock().expect("not poisoned").is_empty());
}

#[tokio::test]
async fn a_token_is_sealed_when_the_op_does_not_encrypt_payloads() {
    let rig = rig();
    let stored = rig
        .seal
        .seal(false, &place(Purpose::Token), Bytes::from_static(PLAINTEXT))
        .await
        .expect("sealed");
    assert_ne!(stored, Bytes::from_static(PLAINTEXT));
    Envelope::parse(&stored).expect("an envelope");
}

#[tokio::test]
async fn a_ciphertext_moved_to_another_call_op_purpose_or_position_is_corrupt() {
    let rig = rig();
    let stored = rig
        .seal
        .seal(
            true,
            &place(Purpose::Request),
            Bytes::from_static(PLAINTEXT),
        )
        .await
        .expect("sealed");
    let elsewhere = [
        Place {
            call_id: "c_2",
            ..place(Purpose::Request)
        },
        Place {
            op_id: "acme.orders.v1/Other",
            ..place(Purpose::Request)
        },
        Place {
            seq: 1,
            ..place(Purpose::Request)
        },
        place(Purpose::Result),
    ];
    for moved in elsewhere {
        assert_eq!(
            rig.seal.open(true, &moved, stored.clone()).await,
            Err(SealFailure::Corrupt(EnvelopeError::AuthenticationFailed)),
            "{moved:?}"
        );
    }
}

#[tokio::test]
async fn bytes_that_are_no_envelope_are_corrupt_when_the_call_is_encrypted() {
    let rig = rig();
    assert_eq!(
        rig.seal
            .open(
                true,
                &place(Purpose::Request),
                Bytes::from_static(PLAINTEXT)
            )
            .await,
        Err(SealFailure::Corrupt(EnvelopeError::UnsupportedVersion {
            found: PLAINTEXT[0]
        }))
    );
}

#[tokio::test]
async fn one_cluster_dek_serves_every_tenant_and_op_of_the_static_provider() {
    let rig = rig();
    let first = rig
        .seal
        .seal(true, &place(Purpose::Request), Bytes::from_static(b"a"))
        .await
        .expect("sealed");
    let other = Place {
        tenant: "globex",
        op_id: "other.v1/Op",
        ..place(Purpose::Request)
    };
    let second = rig
        .seal
        .seal(true, &other, Bytes::from_static(b"b"))
        .await
        .expect("sealed");
    assert_eq!(
        Envelope::parse(&first).expect("an envelope").dek_id(),
        Envelope::parse(&second).expect("an envelope").dek_id()
    );
    assert_eq!(rig.created.lock().expect("not poisoned").len(), 1);
}

#[tokio::test]
async fn a_dek_the_backend_does_not_hold_is_a_key_that_is_gone_not_one_to_ask_again() {
    let rig = rig();
    let stored = rig
        .seal
        .seal(
            true,
            &place(Purpose::Request),
            Bytes::from_static(PLAINTEXT),
        )
        .await
        .expect("sealed");
    let elsewhere = {
        let other = self::rig();
        other.seal
    };
    let failure = elsewhere
        .open(true, &place(Purpose::Request), stored)
        .await
        .expect_err("another node's key is not held");
    assert!(
        matches!(
            failure,
            SealFailure::KeyUnavailable {
                transient: false,
                ..
            }
        ),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_backend_that_does_not_answer_for_the_dek_is_a_key_to_ask_again() {
    let rig = rig();
    let stored = rig
        .seal
        .seal(
            true,
            &place(Purpose::Request),
            Bytes::from_static(PLAINTEXT),
        )
        .await
        .expect("sealed");
    // A node that has not cached the DEK must read it.
    let cold = {
        let fresh = self::rig();
        fresh
            .store
            .deks
            .lock()
            .expect("not poisoned")
            .extend(rig.store.deks.lock().expect("not poisoned").clone());
        *fresh.store.unreachable.lock().expect("not poisoned") = true;
        fresh.seal
    };
    let failure = cold
        .open(true, &place(Purpose::Request), stored)
        .await
        .expect_err("the Backend does not answer");
    assert!(
        matches!(
            failure,
            SealFailure::KeyUnavailable {
                transient: true,
                ..
            }
        ),
        "{failure:?}"
    );
}
