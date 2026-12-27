//! A sealed stream item the node sends again, because it did not learn that the Backend took it, is taken once:
//! the writer appends the bytes it sealed the first time, so the Backend sees the duplicate it is meant to
//! recognise. Run on both Backends, with the real seal over the static key provider.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use ostrel_backend::types::{
    DekId, NewCall, StreamDirection, StreamItem, StreamRef, Ts, WrappedDek,
};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock};
use ostrel_backend_redis::{KeyPrefix, RedisBackend, RedisSettings, RedisTarget};
use ostrel_config::{CapsConfig, PayloadEncryptionConfig};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::payload_seal::PayloadSeal;
use ostrel_core::stream_seal::{ChannelPlace, StreamSealer};
use ostrel_core::stream_writer::{ChannelWriter, WriteRefused};
use ostrel_crypto::{DekManager, DekPolicy, DekStore, KeyProvider, StaticKeyProvider};
use ostrel_e2e::redis::Redis;
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{Dispatch, group_selection};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot, policy_snapshot};
use serde_json::json;

use crate::support::Test;

const OP: &str = "acme.feed.v1.Feed/Chat";
const PLAINTEXT: &[u8] = b"the marker of a sealed stream item";
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Deks(Mutex<HashMap<String, WrappedDek>>);

#[async_trait]
impl DekStore for Deks {
    async fn put_dek(&self, dek: WrappedDek) -> Result<(), BackendError> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(dek.dek_id.clone(), dek);
        Ok(())
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>, BackendError> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id.to_string())
            .cloned())
    }
}

fn seal(clock: &Arc<ManualClock>) -> Result<PayloadSeal, Box<dyn std::error::Error>> {
    let document =
        json!({"keys": [{"id": "pk-1", "status": "active", "key": BASE64.encode([7u8; 32])}]});
    let provider: Arc<dyn KeyProvider> =
        Arc::new(StaticKeyProvider::from_document(&document.to_string())?);
    let policy =
        DekPolicy::from_config(&PayloadEncryptionConfig::default(), &CapsConfig::default())?;
    let manager = DekManager::new(
        provider,
        Arc::new(Deks::default()),
        Arc::clone(clock) as Arc<dyn Clock>,
        policy,
        Arc::new(|_made| {}),
    )?;
    Ok(PayloadSeal::new(
        Arc::new(manager),
        StaticKeyProvider::GRANULARITY,
    ))
}

fn channel_call() -> Result<NewCall, Box<dyn std::error::Error>> {
    let call_id = CallId::generate();
    let op: OpId = OP.parse()?;
    Ok(NewCall {
        forwarded_token: None,
        call_id,
        op,
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: OP.to_owned(),
            contract: "acme.feed.v1".to_owned(),
            revision: 1,
            exchange_pattern: ExchangePattern::Channel.into(),
            client_id: "feed-app".to_owned(),
            scope: "feed".to_owned(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                timeout_ms: u64::try_from(TIMEOUT.as_millis())?,
                result_retention_ms: 60_000,
                group_selection: Some(policy_snapshot::GroupSelection {
                    prefer_instance_labels: HashMap::new(),
                    prefer_instance_wait_ms: 0,
                    mode: group_selection::Mode::Any.into(),
                    preferred: Vec::new(),
                    target: None,
                }),
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        timeout: TIMEOUT,
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8])?,
    })
}

async fn a_sealed_item_sent_twice_is_taken_once(
    backend: &dyn Backend,
    clock: Arc<ManualClock>,
) -> Test {
    let now = clock.now();
    let call = channel_call()?;
    let (call_id, deadline) = (
        call.call_id,
        ostrel_backend::instant_after(now, call.timeout).ok_or("the test deadline is in range")?,
    );
    backend.admit(call).await?;
    let up = StreamRef {
        call_id,
        direction: StreamDirection::Up,
    };
    backend.grant(&up, 4, 1_000).await?;
    let seal = seal(&clock)?;
    let node_clock = NodeClock::sync(Arc::clone(&clock) as Arc<dyn Clock>, backend).await?;
    let sealer = StreamSealer::new(&seal, &node_clock);
    let writer = ChannelWriter::up(ChannelPlace {
        call_id,
        op: OP.parse()?,
        tenant: "acme".to_owned(),
        encrypt_payloads: true,
        deadline,
    });

    writer
        .item(backend, &sealer, 1, Bytes::from_static(PLAINTEXT))
        .await?;
    writer
        .item(backend, &sealer, 1, Bytes::from_static(PLAINTEXT))
        .await?;

    let state = backend.stream_state(&up).await?;
    assert_eq!(
        (state.last_seq, state.cum_bytes),
        (1, u64::try_from(PLAINTEXT.len())?)
    );
    let held = backend.read(&up, 1, 10).await?;
    let [
        StreamItem::Item {
            seq: 1,
            payload,
            charged,
        },
    ] = held.as_slice()
    else {
        return Err(format!("the channel holds one item, not {held:?}").into());
    };
    assert_eq!(*charged, u64::try_from(PLAINTEXT.len())?);
    assert!(
        !payload
            .windows(PLAINTEXT.len())
            .any(|window| window == PLAINTEXT),
        "the Backend holds an envelope, not the plaintext"
    );

    let other = writer
        .item(
            backend,
            &sealer,
            1,
            Bytes::from_static(b"another item at seq 1"),
        )
        .await;
    assert!(matches!(other, Err(WriteRefused::OutOfOrder)), "{other:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn on_the_memory_backend_a_sealed_item_sent_twice_is_taken_once() -> Test {
    let clock = Arc::new(ManualClock::new(Ts::try_from(1_800_000_000_000_000)?));
    let backend = ostrel_backend_memory::MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>);

    a_sealed_item_sent_twice_is_taken_once(&backend, clock).await
}

#[tokio::test(flavor = "multi_thread")]
async fn on_redis_a_sealed_item_sent_twice_is_taken_once() -> Test {
    let redis = Redis::start().await?;
    let clock = Arc::new(ManualClock::new(Ts::try_from(1_800_000_000_000_000)?));
    let settings = RedisSettings::new(
        RedisTarget::standalone(redis.url())?,
        KeyPrefix::new(format!("sealed-duplicate-{}:", CallId::generate()))?,
        NonZeroU32::new(4).ok_or("a pool needs a connection")?,
        Duration::from_secs(10),
    )?;
    let backend = RedisBackend::connect_with_clock(settings, Arc::clone(&clock)).await?;

    a_sealed_item_sent_twice_is_taken_once(&backend, clock).await
}
