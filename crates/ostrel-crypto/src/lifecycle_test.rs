use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_config::{
    CapsConfig, ConfigDuration, DekCacheConfig, DekRotationConfig, PayloadEncryptionConfig,
};
use tokio::sync::Notify;

use super::*;
use crate::{DekPlain, KeyProvider, ProviderError, ProviderId, StaticKeyProvider};

const START: i64 = 1_000_000_000_000_000;
const MAX_AGE: Duration = Duration::from_secs(10);
const CACHE_TTL: Duration = Duration::from_secs(30);
const MILLI: Duration = Duration::from_millis(1);
const DAY: Duration = Duration::from_hours(24);

fn at(micros: i64) -> Ts {
    Ts::try_from(micros).expect("after the epoch")
}

fn secs(seconds: u64) -> ConfigDuration {
    ConfigDuration::from_secs(seconds)
}

fn caps(timeout: u64, dedup: u64, result: u64) -> CapsConfig {
    CapsConfig {
        max_timeout: secs(timeout),
        max_dedup_window: secs(dedup),
        max_result_retention: secs(result),
        ..CapsConfig::default()
    }
}

fn policy_of(max_uses: u64, entries: u32, caps: &CapsConfig) -> DekPolicy {
    let config = PayloadEncryptionConfig {
        dek_rotation: DekRotationConfig {
            max_age: ConfigDuration::from_secs(MAX_AGE.as_secs()),
            max_uses,
        },
        dek_cache: DekCacheConfig {
            max_entries: entries,
            ttl: ConfigDuration::from_secs(CACHE_TTL.as_secs()),
        },
        ..PayloadEncryptionConfig::default()
    };
    DekPolicy::from_config(&config, caps).expect("a valid policy")
}

#[derive(Default)]
struct Gate {
    entered: Notify,
    release: Notify,
}

#[derive(Default)]
struct FakeStore {
    deks: Mutex<HashMap<String, WrappedDek>>,
    puts: Mutex<Vec<String>>,
    gets: Mutex<Vec<String>>,
    gate: Mutex<Option<Arc<Gate>>>,
    get_gate: Mutex<Option<Arc<Gate>>>,
    fail_next_put: AtomicBool,
    fail_next_get: AtomicBool,
}

impl FakeStore {
    fn hold_puts(&self) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *self.gate.lock().expect("not poisoned") = Some(Arc::clone(&gate));
        gate
    }

    fn hold_gets(&self) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *self.get_gate.lock().expect("not poisoned") = Some(Arc::clone(&gate));
        gate
    }

    fn holds(&self, dek_id: &str) -> bool {
        self.deks.lock().expect("not poisoned").contains_key(dek_id)
    }

    fn stored(&self, dek_id: &str) -> WrappedDek {
        self.deks
            .lock()
            .expect("not poisoned")
            .get(dek_id)
            .cloned()
            .expect("the DEK was stored")
    }

    fn put_count(&self) -> usize {
        self.puts.lock().expect("not poisoned").len()
    }

    fn get_count(&self) -> usize {
        self.gets.lock().expect("not poisoned").len()
    }
}

fn down() -> BackendError {
    BackendError::Conflict {
        detail: "the store is down".to_owned(),
    }
}

#[async_trait]
impl DekStore for FakeStore {
    async fn put_dek(&self, dek: WrappedDek) -> Result<(), BackendError> {
        self.puts
            .lock()
            .expect("not poisoned")
            .push(dek.dek_id.clone());
        let gate = self.gate.lock().expect("not poisoned").clone();
        if let Some(gate) = gate {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        if self.fail_next_put.swap(false, Ordering::SeqCst) {
            return Err(down());
        }
        self.deks
            .lock()
            .expect("not poisoned")
            .entry(dek.dek_id.clone())
            .or_insert(dek);
        Ok(())
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>, BackendError> {
        self.gets.lock().expect("not poisoned").push(id.to_string());
        let gate = self.get_gate.lock().expect("not poisoned").clone();
        if let Some(gate) = gate {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        if self.fail_next_get.swap(false, Ordering::SeqCst) {
            return Err(down());
        }
        Ok(self
            .deks
            .lock()
            .expect("not poisoned")
            .get(&id.to_string())
            .cloned())
    }
}

struct CountingProvider {
    inner: StaticKeyProvider,
    new_deks: AtomicUsize,
    unwraps: AtomicUsize,
    refuse_new: AtomicBool,
    new_failure: Mutex<Option<ProviderError>>,
    unwrap_failure: Mutex<Option<ProviderError>>,
    hold_new: Mutex<Option<(String, Arc<Gate>)>>,
    hold_unwrap: Mutex<Option<(String, Arc<Gate>)>>,
    id: u8,
}

impl CountingProvider {
    fn new() -> Arc<Self> {
        let document = serde_json::json!({"keys": [
            {"id": "pk-1", "status": "active", "key": BASE64.encode([5u8; 32])}
        ]});
        Arc::new(Self {
            inner: StaticKeyProvider::from_document(&document.to_string()).expect("valid"),
            new_deks: AtomicUsize::new(0),
            unwraps: AtomicUsize::new(0),
            refuse_new: AtomicBool::new(false),
            new_failure: Mutex::new(None),
            unwrap_failure: Mutex::new(None),
            hold_new: Mutex::new(None),
            hold_unwrap: Mutex::new(None),
            id: ProviderId::Static.as_u8(),
        })
    }

    /// The provider does not answer `new_dek` of the scope of `op` until the gate is released.
    fn hold_new_of(&self, op: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *self.hold_new.lock().expect("not poisoned") = Some((op.to_owned(), Arc::clone(&gate)));
        gate
    }

    /// The provider does not answer `unwrap` of the DEK `dek_id` until the gate is released.
    fn hold_unwrap_of(&self, dek_id: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *self.hold_unwrap.lock().expect("not poisoned") =
            Some((dek_id.to_owned(), Arc::clone(&gate)));
        gate
    }
}

#[async_trait]
impl KeyProvider for CountingProvider {
    fn id(&self) -> u8 {
        self.id
    }

    async fn new_dek(&self, scope: &DekScope) -> Result<(DekPlain, WrappedDek), ProviderError> {
        if self.refuse_new.load(Ordering::SeqCst) {
            return Err(ProviderError::WrapFailed);
        }
        self.new_deks.fetch_add(1, Ordering::SeqCst);
        let held = self.hold_new.lock().expect("not poisoned").clone();
        if let Some((op, gate)) = held
            && op == scope.op()
        {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        if let Some(failure) = self.new_failure.lock().expect("not poisoned").clone() {
            return Err(failure);
        }
        self.inner.new_dek(scope).await
    }

    async fn unwrap(&self, w: &WrappedDek) -> Result<DekPlain, ProviderError> {
        self.unwraps.fetch_add(1, Ordering::SeqCst);
        let held = self.hold_unwrap.lock().expect("not poisoned").clone();
        if let Some((dek_id, gate)) = held
            && dek_id == w.dek_id
        {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        if let Some(failure) = self.unwrap_failure.lock().expect("not poisoned").clone() {
            return Err(failure);
        }
        self.inner.unwrap(w).await
    }
}

struct Created {
    event: DekCreated,
    already_stored: bool,
}

struct Node {
    manager: DekManager,
    created: Arc<Mutex<Vec<Created>>>,
}

struct Harness {
    store: Arc<FakeStore>,
    provider: Arc<CountingProvider>,
    clock: Arc<ManualClock>,
    node: Node,
}

impl Harness {
    fn new(policy: DekPolicy) -> Self {
        let store = Arc::new(FakeStore::default());
        let provider = CountingProvider::new();
        let clock = Arc::new(ManualClock::new(at(START)));
        let node = Self::node_on(&store, &provider, &clock, policy);
        Self {
            store,
            provider,
            clock,
            node,
        }
    }

    fn node_on(
        store: &Arc<FakeStore>,
        provider: &Arc<CountingProvider>,
        clock: &Arc<ManualClock>,
        policy: DekPolicy,
    ) -> Node {
        let created = Arc::new(Mutex::new(Vec::new()));
        let sink_created = Arc::clone(&created);
        let sink_store = Arc::clone(store);
        let sink: DekCreatedSink = Arc::new(move |event: DekCreated| {
            let already_stored = sink_store.holds(&event.dek_id);
            sink_created.lock().expect("not poisoned").push(Created {
                event,
                already_stored,
            });
        });
        let manager = DekManager::new(
            Arc::clone(provider) as Arc<dyn KeyProvider>,
            Arc::clone(store) as Arc<dyn DekStore>,
            Arc::clone(clock) as Arc<dyn Clock>,
            policy,
            sink,
        )
        .expect("a known provider");
        Node { manager, created }
    }

    /// Another node of the cluster: the same store and key provider, its own empty cache.
    fn other_node(&self, policy: DekPolicy) -> Node {
        Self::node_on(&self.store, &self.provider, &self.clock, policy)
    }

    fn advance(&self, by: Duration) {
        self.clock.advance(by).expect("the clock moves");
    }
}

fn default_caps() -> CapsConfig {
    caps(4 * 3600, 168 * 3600, 24 * 3600)
}

fn standard() -> Harness {
    Harness::new(policy_of(1_000, 100, &default_caps()))
}

fn scope(op: &str) -> DekScope {
    DekScope::of(ostrel_config::DekScope::TenantOp, "acme", op)
}

async fn sealing_id(node: &Node, scope: &DekScope) -> String {
    node.manager.sealing_key(scope).await.expect("a DEK").dek_id
}

#[test]
fn the_policy_reads_the_rotation_the_cache_and_the_retention_from_the_config() {
    let policy = policy_of(7, 3, &default_caps());

    assert_eq!(policy.max_age(), MAX_AGE);
    assert_eq!(policy.max_uses(), 7);
    assert_eq!(policy.cache_entries().get(), 3);
    assert_eq!(policy.cache_ttl(), CACHE_TTL);
}

#[test]
fn a_wrapped_dek_outlives_its_age_every_call_and_the_longest_retention_by_a_day() {
    let by_dedup = policy_of(1, 1, &caps(100, 5_000, 300));
    let by_result = policy_of(1, 1, &caps(100, 300, 5_000));

    assert_eq!(
        by_dedup.retention(),
        MAX_AGE + Duration::from_mins(85) + DAY
    );
    assert_eq!(
        by_result.retention(),
        MAX_AGE + Duration::from_mins(85) + DAY
    );
}

#[test]
fn a_cache_of_no_entries_is_refused() {
    let config = PayloadEncryptionConfig {
        dek_cache: DekCacheConfig {
            max_entries: 0,
            ttl: secs(1),
        },
        ..PayloadEncryptionConfig::default()
    };

    assert_eq!(
        DekPolicy::from_config(&config, &default_caps()).map(|_| ()),
        Err(DekPolicyError::NoCacheEntries)
    );
}

#[test]
fn a_retention_beyond_what_a_duration_holds_is_refused() {
    let mut huge = default_caps();
    huge.max_timeout = ConfigDuration::MAX;

    assert_eq!(
        DekPolicy::from_config(&PayloadEncryptionConfig::default(), &huge).map(|_| ()),
        Err(DekPolicyError::RetentionOverflow)
    );
}

#[test]
fn a_manager_refuses_a_provider_whose_id_no_envelope_can_name() {
    let store = Arc::new(FakeStore::default());
    let provider = Arc::new(CountingProvider {
        id: 9,
        ..Arc::into_inner(CountingProvider::new()).expect("one owner")
    });

    let error = DekManager::new(
        provider as Arc<dyn KeyProvider>,
        store as Arc<dyn DekStore>,
        Arc::new(ManualClock::new(at(START))) as Arc<dyn Clock>,
        policy_of(1, 1, &default_caps()),
        Arc::new(|_event| {}),
    )
    .map(|_| ())
    .expect_err("provider 9 does not exist");

    assert!(matches!(error, DekError::UnknownProvider { id: 9 }));
}

#[tokio::test]
async fn the_first_need_of_a_scope_makes_a_dek_stores_it_and_names_the_provider() {
    let h = standard();

    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");

    assert_eq!(sealing.provider, ProviderId::Static);
    assert_eq!(h.provider.new_deks.load(Ordering::SeqCst), 1);
    assert_eq!(h.store.put_count(), 1);
    let stored = h.store.stored(&sealing.dek_id);
    assert_eq!(
        (stored.tenant.as_str(), stored.op.as_str()),
        ("acme", "a/B")
    );
}

#[tokio::test]
async fn a_stored_dek_expires_after_its_age_the_longest_call_and_the_longest_retention_plus_a_day()
{
    let h = Harness::new(policy_of(1_000, 100, &caps(100, 5_000, 300)));

    let id = sealing_id(&h.node, &scope("a/B")).await;

    let stored = h.store.stored(&id);
    assert_eq!(stored.created_at_unix_us, START);
    let retention = MAX_AGE + Duration::from_mins(85) + DAY;
    assert_eq!(
        stored.expires_at_unix_us,
        START + i64::try_from(retention.as_micros()).expect("fits")
    );
}

#[tokio::test]
async fn the_dek_is_stored_before_the_first_seal_names_it() {
    let h = standard();
    let gate = h.store.hold_puts();
    let manager = Arc::new(h.node.manager);
    let waiting = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.sealing_key(&scope("a/B")).await })
    };

    gate.entered.notified().await;

    assert!(
        !waiting.is_finished(),
        "the key is not handed out while the store holds the put"
    );
    assert!(
        !h.store
            .holds(&h.store.puts.lock().expect("not poisoned")[0])
    );
    gate.release.notify_one();
    let sealing = waiting.await.expect("joins").expect("a DEK");
    assert!(
        h.store.holds(&sealing.dek_id),
        "stored before it was handed out"
    );
}

#[tokio::test]
async fn two_first_needs_at_once_make_one_dek() {
    let h = standard();
    let gate = h.store.hold_puts();
    let manager = Arc::new(h.node.manager);
    let first = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.sealing_key(&scope("a/B")).await })
    };
    gate.entered.notified().await;
    let second = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.sealing_key(&scope("a/B")).await })
    };

    gate.release.notify_one();
    let first = first.await.expect("joins").expect("a DEK");
    let second = second.await.expect("joins").expect("a DEK");

    assert_eq!(first.dek_id, second.dek_id);
    assert_eq!(h.store.put_count(), 1);
    assert_eq!(h.provider.new_deks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_scope_keeps_its_dek_between_calls_and_another_scope_gets_its_own() {
    let h = standard();

    let first = sealing_id(&h.node, &scope("a/B")).await;
    let again = sealing_id(&h.node, &scope("a/B")).await;
    let other = sealing_id(&h.node, &scope("a/C")).await;

    assert_eq!(first, again);
    assert_ne!(first, other);
    assert_eq!(h.store.put_count(), 2);
}

#[tokio::test]
async fn a_dek_serves_exactly_max_uses_encryptions_and_the_next_gets_a_new_one() {
    let h = Harness::new(policy_of(3, 100, &default_caps()));

    let first = sealing_id(&h.node, &scope("a/B")).await;
    let second = sealing_id(&h.node, &scope("a/B")).await;
    let third = sealing_id(&h.node, &scope("a/B")).await;
    let fourth = sealing_id(&h.node, &scope("a/B")).await;
    let fifth = sealing_id(&h.node, &scope("a/B")).await;

    assert_eq!(
        [&second, &third],
        [&first, &first],
        "one under and at the limit"
    );
    assert_ne!(fourth, first, "one over the limit");
    assert_eq!(fifth, fourth);
    assert_eq!(h.store.put_count(), 2);
}

#[tokio::test]
async fn a_max_uses_of_one_gives_every_encryption_its_own_dek() {
    let h = Harness::new(policy_of(1, 100, &default_caps()));

    let first = sealing_id(&h.node, &scope("a/B")).await;
    let second = sealing_id(&h.node, &scope("a/B")).await;

    assert_ne!(first, second);
}

#[tokio::test]
async fn a_dek_is_retired_exactly_when_it_reaches_max_age() {
    let h = standard();
    let first = sealing_id(&h.node, &scope("a/B")).await;

    h.advance(MAX_AGE.saturating_sub(MILLI));
    let just_under = sealing_id(&h.node, &scope("a/B")).await;
    h.advance(MILLI);
    let at_the_age = sealing_id(&h.node, &scope("a/B")).await;

    assert_eq!(just_under, first);
    assert_ne!(at_the_age, first);
}

#[tokio::test]
async fn the_uses_of_one_scope_do_not_count_against_another() {
    let h = Harness::new(policy_of(2, 100, &default_caps()));

    let b1 = sealing_id(&h.node, &scope("a/B")).await;
    let _c1 = sealing_id(&h.node, &scope("a/C")).await;
    let b2 = sealing_id(&h.node, &scope("a/B")).await;

    assert_eq!(b1, b2);
}

#[tokio::test]
async fn a_retired_dek_still_opens_the_payloads_it_sealed() {
    let h = Harness::new(policy_of(1, 100, &default_caps()));
    let first = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    let _second = sealing_id(&h.node, &scope("a/B")).await;

    let opened = h
        .node
        .manager
        .opening_key(&first.dek_id)
        .await
        .expect("opens");

    assert_eq!(opened.as_bytes(), first.key.as_bytes());
    assert_eq!(h.store.get_count(), 0, "the node's own DEK needs no read");
}

#[tokio::test]
async fn a_store_that_refuses_the_put_hands_out_no_key_and_the_next_call_starts_again() {
    let h = standard();
    h.store.fail_next_put.store(true, Ordering::SeqCst);

    let error = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .map(|_| ())
        .expect_err("refused");
    let refused_id = h.store.puts.lock().expect("not poisoned")[0].clone();
    let next = sealing_id(&h.node, &scope("a/B")).await;

    assert!(matches!(
        error,
        DekError::Store(BackendError::Conflict { .. })
    ));
    assert_ne!(
        next, refused_id,
        "the DEK that was not stored is never used"
    );
    assert!(h.store.holds(&next));
    assert!(!h.store.holds(&refused_id));
    assert_eq!(h.node.created.lock().expect("not poisoned").len(), 1);
}

#[tokio::test]
async fn a_key_provider_that_refuses_makes_no_dek_and_stores_nothing() {
    let h = standard();
    h.provider.refuse_new.store(true, Ordering::SeqCst);

    let error = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .map(|_| ())
        .expect_err("refused");

    assert!(matches!(
        error,
        DekError::Provider(ProviderError::WrapFailed)
    ));
    assert_eq!(h.store.put_count(), 0);
    assert!(h.node.created.lock().expect("not poisoned").is_empty());
}

#[tokio::test]
async fn a_clock_too_near_the_end_of_time_to_date_the_dek_refuses_before_storing() {
    let store = Arc::new(FakeStore::default());
    let provider = CountingProvider::new();
    let clock = Arc::new(ManualClock::new(at(i64::MAX)));
    let node = Harness::node_on(&store, &provider, &clock, policy_of(1, 1, &default_caps()));

    let error = node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .map(|_| ())
        .expect_err("no date");

    assert!(matches!(error, DekError::TimeOutOfRange));
    assert_eq!(store.put_count(), 0);
}

#[tokio::test]
async fn another_node_reads_the_dek_from_the_store_unwraps_it_once_and_then_caches_it() {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));

    let first = other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("opens");
    let again = other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("opens");

    assert_eq!(first.as_bytes(), sealing.key.as_bytes());
    assert_eq!(again.as_bytes(), sealing.key.as_bytes());
    assert_eq!(h.store.get_count(), 1);
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 1);
}

/// Polls `future` once: it has then run as far as it can without an event another task or the test must cause.
async fn polled_once<F: Future + Unpin>(future: &mut F) -> std::task::Poll<F::Output> {
    std::future::poll_fn(|cx| std::task::Poll::Ready(std::pin::Pin::new(&mut *future).poll(cx)))
        .await
}

/// Polls `future` once and returns what it answered: it must not wait for anything another task holds.
async fn ready_now<F: Future + Unpin>(future: &mut F) -> F::Output {
    match polled_once(future).await {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("the future waits for something it should not wait for"),
    }
}

impl DekManager {
    fn scopes_held(&self) -> usize {
        self.scopes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

#[tokio::test]
async fn a_scope_whose_provider_hangs_holds_back_no_other_scope_from_sealing() {
    let h = standard();
    let hit = sealing_id(&h.node, &scope("a/hit")).await;
    let hanging = h.provider.hold_new_of("a/hangs");
    let creating_scope = scope("a/hangs");
    let mut creating = Box::pin(h.node.manager.sealing_key(&creating_scope));
    assert!(polled_once(&mut creating).await.is_pending());
    hanging.entered.notified().await;

    let again_scope = scope("a/hit");

    let mut again = Box::pin(h.node.manager.sealing_key(&again_scope));
    let fresh_scope = scope("a/fresh");
    let mut fresh = Box::pin(h.node.manager.sealing_key(&fresh_scope));
    let again = ready_now(&mut again).await.expect("a hit");
    let fresh = ready_now(&mut fresh).await.expect("a DEK of its own");

    assert_eq!(again.dek_id, hit, "a cache hit of another scope");
    assert_ne!(fresh.dek_id, hit, "a miss of another scope");
    hanging.release.notify_one();
    creating.await.expect("the hanging scope gets its DEK");
}

#[tokio::test]
async fn a_dek_whose_unwrap_hangs_holds_back_the_opening_of_no_other_dek_and_no_sealing() {
    let h = standard();
    let slow = sealing_id(&h.node, &scope("a/slow")).await;
    let quick = sealing_id(&h.node, &scope("a/quick")).await;
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));
    let hanging = h.provider.hold_unwrap_of(&slow);
    let mut opening_slow = Box::pin(other.manager.opening_key(&slow));
    assert!(polled_once(&mut opening_slow).await.is_pending());
    hanging.entered.notified().await;

    let mut opening_quick = Box::pin(other.manager.opening_key(&quick));
    let sealing_scope = scope("a/own");
    let mut sealing = Box::pin(other.manager.sealing_key(&sealing_scope));
    let opened = ready_now(&mut opening_quick).await.expect("opens");
    ready_now(&mut sealing).await.expect("a DEK");

    assert_eq!(
        opened.as_bytes(),
        h.node
            .manager
            .opening_key(&quick)
            .await
            .expect("cached")
            .as_bytes()
    );
    hanging.release.notify_one();
    opening_slow.await.expect("the slow DEK opens");
}

#[tokio::test]
async fn a_scope_that_is_sealed_with_while_its_dek_is_created_waits_for_that_dek_alone() {
    let h = standard();
    let hanging = h.provider.hold_new_of("a/hangs");
    let first_scope = scope("a/hangs");
    let mut first = Box::pin(h.node.manager.sealing_key(&first_scope));
    assert!(polled_once(&mut first).await.is_pending());
    hanging.entered.notified().await;
    let second_scope = scope("a/hangs");
    let mut second = Box::pin(h.node.manager.sealing_key(&second_scope));

    assert!(polled_once(&mut second).await.is_pending());
    hanging.release.notify_one();
    let first = first.await.expect("a DEK");
    let second = second.await.expect("the same DEK");

    assert_eq!(first.dek_id, second.dek_id);
    assert_eq!(h.provider.new_deks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn two_openings_of_one_dek_at_once_read_it_and_unwrap_it_once() {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));
    let gate = h.store.hold_gets();
    let mut first = Box::pin(other.manager.opening_key(&sealing.dek_id));
    let mut second = Box::pin(other.manager.opening_key(&sealing.dek_id));

    assert!(polled_once(&mut first).await.is_pending());
    assert!(polled_once(&mut second).await.is_pending());
    assert_eq!(
        h.store.get_count(),
        1,
        "the second opening waits for the first and does not read the DEK again"
    );
    gate.release.notify_one();
    let (first, second) = (first.await.expect("opens"), second.await.expect("opens"));

    assert_eq!(first.as_bytes(), sealing.key.as_bytes());
    assert_eq!(second.as_bytes(), sealing.key.as_bytes());
    assert_eq!(h.store.get_count(), 1);
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_dek_the_store_does_not_hold_is_unknown_and_the_provider_is_not_asked() {
    let h = standard();
    let id = DekId::generate().to_string();

    let error = h
        .node
        .manager
        .opening_key(&id)
        .await
        .map(|_| ())
        .expect_err("unknown");

    assert!(
        matches!(&error, DekError::Unknown { dek_id } if *dek_id == id),
        "{error:?}"
    );
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_provider_that_cannot_unwrap_is_a_refusal_and_not_an_unknown_dek() {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    h.store
        .deks
        .lock()
        .expect("not poisoned")
        .get_mut(&sealing.dek_id)
        .expect("stored")
        .wrapped_key[20] ^= 1;
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));

    let error = other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .map(|_| ())
        .expect_err("corrupt");

    assert!(
        matches!(&error, DekError::Provider(ProviderError::UnwrapFailed { dek_id }) if *dek_id == sealing.dek_id),
        "{error:?}"
    );
}

#[tokio::test]
async fn an_id_that_is_no_dek_id_is_refused_without_asking_the_store() {
    let h = standard();

    let error = h
        .node
        .manager
        .opening_key("nope")
        .await
        .map(|_| ())
        .expect_err("malformed");

    assert!(matches!(&error, DekError::MalformedDekId { dek_id } if dek_id == "nope"));
    assert_eq!(h.store.get_count(), 0);
}

#[tokio::test]
async fn a_store_that_fails_the_read_is_a_store_error_and_the_next_read_succeeds() {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));
    h.store.fail_next_get.store(true, Ordering::SeqCst);

    let error = other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .map(|_| ())
        .expect_err("down");
    let retried = other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("opens");

    assert!(matches!(
        error,
        DekError::Store(BackendError::Conflict { .. })
    ));
    assert_eq!(retried.as_bytes(), sealing.key.as_bytes());
}

#[tokio::test]
async fn a_cached_dek_is_read_again_once_the_cache_ttl_has_passed_since_it_was_cached() {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));
    other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("opens");

    h.advance(CACHE_TTL.saturating_sub(MILLI));
    other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("a hit");
    assert_eq!(h.store.get_count(), 1);
    h.advance(MILLI);
    other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("read again");

    assert_eq!(h.store.get_count(), 2);
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_cache_keeps_the_most_recently_used_deks_when_it_is_full() {
    let h = standard();
    let mut ids = Vec::new();
    for op in ["a/1", "a/2", "a/3"] {
        ids.push(sealing_id(&h.node, &scope(op)).await);
    }
    let other = h.other_node(policy_of(1_000, 2, &default_caps()));
    other.manager.opening_key(&ids[0]).await.expect("opens");
    other.manager.opening_key(&ids[1]).await.expect("opens");
    other
        .manager
        .opening_key(&ids[0])
        .await
        .expect("a hit that makes the first the more recent");
    assert_eq!(h.store.get_count(), 2);

    other
        .manager
        .opening_key(&ids[2])
        .await
        .expect("opens and evicts the second");
    other
        .manager
        .opening_key(&ids[0])
        .await
        .expect("still cached");
    assert_eq!(h.store.get_count(), 3);
    other
        .manager
        .opening_key(&ids[1])
        .await
        .expect("read again");

    assert_eq!(h.store.get_count(), 4);
}

#[tokio::test]
async fn an_evicted_dek_is_dropped_when_no_caller_holds_it() {
    let h = standard();
    let first = sealing_id(&h.node, &scope("a/1")).await;
    let second = sealing_id(&h.node, &scope("a/2")).await;
    let other = h.other_node(policy_of(1_000, 1, &default_caps()));
    let opened = other.manager.opening_key(&first).await.expect("opens");
    let weak = Arc::downgrade(&opened);
    drop(opened);
    assert!(weak.upgrade().is_some(), "the cache holds it");

    other.manager.opening_key(&second).await.expect("opens");

    assert!(weak.upgrade().is_none());
}

#[tokio::test]
async fn a_dek_is_announced_once_when_it_is_created_after_it_is_stored() {
    let h = Harness::new(policy_of(2, 100, &default_caps()));

    let first = sealing_id(&h.node, &scope("a/B")).await;
    let _again = sealing_id(&h.node, &scope("a/B")).await;
    let after_rotation = sealing_id(&h.node, &scope("a/B")).await;

    let created = h.node.created.lock().expect("not poisoned");
    assert_eq!(created.len(), 2);
    assert_eq!(
        created[0].event,
        DekCreated {
            dek_id: first,
            scope: scope("a/B")
        }
    );
    assert_eq!(created[1].event.dek_id, after_rotation);
    assert!(created.iter().all(|entry| entry.already_stored));
}

#[test]
fn a_dek_failure_is_transient_only_when_asking_again_can_help() {
    let transient = [
        DekError::Provider(ProviderError::Unavailable {
            reason: "throttled".to_owned(),
        }),
        DekError::Store(BackendError::NotExecuted {
            source: "no connection".into(),
        }),
        DekError::Store(BackendError::Ambiguous {
            source: "timed out".into(),
        }),
    ];
    for failure in transient {
        assert!(failure.is_transient(), "{failure} is transient");
    }
    let permanent = [
        DekError::Provider(ProviderError::Refused {
            reason: "disabled".to_owned(),
        }),
        DekError::Provider(ProviderError::UnwrapFailed {
            dek_id: "d_1".to_owned(),
        }),
        DekError::Store(BackendError::Conflict {
            detail: "x".to_owned(),
        }),
        DekError::Store(BackendError::Invalid {
            detail: "x".to_owned(),
        }),
        DekError::Store(BackendError::Internal { source: "x".into() }),
        DekError::UnknownProvider { id: 9 },
        DekError::Unknown {
            dek_id: "d_1".to_owned(),
        },
        DekError::MalformedDekId {
            dek_id: "x".to_owned(),
        },
        DekError::TimeOutOfRange,
    ];
    for failure in permanent {
        assert!(!failure.is_transient(), "{failure} is permanent");
    }
}

const LONG_AGE: Duration = Duration::from_hours(1);

fn refusal() -> ProviderError {
    ProviderError::Refused {
        reason: "DisabledException: the key is disabled".to_owned(),
    }
}

fn outage() -> ProviderError {
    ProviderError::Unavailable {
        reason: "ThrottlingException: slow down".to_owned(),
    }
}

/// A node that checks the DEKs of the tenant `acme` with the key provider, a scope of its own key, and whose
/// DEKs live far longer than the cache ttl.
fn keyed_node(h: &Harness) -> Node {
    let config = PayloadEncryptionConfig {
        dek_rotation: DekRotationConfig {
            max_age: ConfigDuration::from_secs(LONG_AGE.as_secs()),
            max_uses: 1_000,
        },
        dek_cache: DekCacheConfig {
            max_entries: 100,
            ttl: ConfigDuration::from_secs(CACHE_TTL.as_secs()),
        },
        ..PayloadEncryptionConfig::default()
    };
    let created = Arc::new(Mutex::new(Vec::new()));
    let sink: DekCreatedSink = Arc::new(|_event: DekCreated| {});
    let manager = DekManager::new(
        Arc::clone(&h.provider) as Arc<dyn KeyProvider>,
        Arc::clone(&h.store) as Arc<dyn DekStore>,
        Arc::clone(&h.clock) as Arc<dyn Clock>,
        DekPolicy::from_config(&config, &default_caps()).expect("a valid policy"),
        sink,
    )
    .expect("a known provider")
    .with_revalidation(Arc::new(|scope: &DekScope| scope.tenant() == "acme"));
    Node { manager, created }
}

fn keyed_scope() -> DekScope {
    DekScope::of(ostrel_config::DekScope::TenantOp, "acme", "charge")
}

fn unkeyed_scope() -> DekScope {
    DekScope::of(ostrel_config::DekScope::TenantOp, "globex", "charge")
}

#[tokio::test]
async fn a_dek_of_a_keyed_scope_is_checked_with_the_provider_exactly_when_the_cache_ttl_has_passed()
{
    let h = standard();
    let node = keyed_node(&h);
    let first = sealing_id(&node, &keyed_scope()).await;
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 0);

    h.advance(CACHE_TTL.saturating_sub(MILLI));
    let just_under = sealing_id(&node, &keyed_scope()).await;
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 0);
    h.advance(MILLI);
    let at_the_ttl = sealing_id(&node, &keyed_scope()).await;
    let again = sealing_id(&node, &keyed_scope()).await;
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 1);
    h.advance(CACHE_TTL);
    let next_period = sealing_id(&node, &keyed_scope()).await;

    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 2);
    for id in [just_under, at_the_ttl, again, next_period] {
        assert_eq!(id, first);
    }
}

#[tokio::test]
async fn a_dek_of_a_scope_with_no_key_of_its_own_is_never_checked() {
    let h = standard();
    let node = keyed_node(&h);
    let first = sealing_id(&node, &unkeyed_scope()).await;

    h.advance(CACHE_TTL * 10);
    let later = sealing_id(&node, &unkeyed_scope()).await;

    assert_eq!(later, first);
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_dek_the_provider_refuses_at_the_check_is_retired_and_nothing_is_sealed_with_it_again() {
    let h = standard();
    let node = keyed_node(&h);
    let first = sealing_id(&node, &keyed_scope()).await;
    h.advance(CACHE_TTL);
    *h.provider.unwrap_failure.lock().expect("not poisoned") = Some(refusal());
    *h.provider.new_failure.lock().expect("not poisoned") = Some(refusal());

    let at_the_check = node.manager.sealing_key(&keyed_scope()).await.map(|_| ());
    let after = node.manager.sealing_key(&keyed_scope()).await.map(|_| ());

    assert!(
        matches!(&at_the_check, Err(DekError::Provider(failure)) if *failure == refusal()),
        "{at_the_check:?}"
    );
    assert!(
        matches!(&after, Err(DekError::Provider(failure)) if *failure == refusal()),
        "{after:?}"
    );
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 1);
    assert_eq!(h.provider.new_deks.load(Ordering::SeqCst), 2);

    *h.provider.unwrap_failure.lock().expect("not poisoned") = None;
    *h.provider.new_failure.lock().expect("not poisoned") = None;
    let renewed = sealing_id(&node, &keyed_scope()).await;
    assert_ne!(renewed, first);
}

#[tokio::test]
async fn a_dek_the_provider_could_not_be_reached_for_at_the_check_is_kept_and_checked_again_on_the_next_use()
 {
    let h = standard();
    let node = keyed_node(&h);
    let first = sealing_id(&node, &keyed_scope()).await;
    h.advance(CACHE_TTL);
    *h.provider.unwrap_failure.lock().expect("not poisoned") = Some(outage());

    let during = node.manager.sealing_key(&keyed_scope()).await.map(|_| ());
    let still_during = node.manager.sealing_key(&keyed_scope()).await.map(|_| ());
    *h.provider.unwrap_failure.lock().expect("not poisoned") = None;
    let after = sealing_id(&node, &keyed_scope()).await;

    assert!(
        matches!(&during, Err(DekError::Provider(failure)) if *failure == outage()),
        "{during:?}"
    );
    assert!(still_during.is_err());
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 3);
    assert_eq!(after, first);
}

#[tokio::test]
async fn a_cached_dek_opens_until_the_cache_ttl_and_the_provider_decides_again_at_it() {
    let h = standard();
    let maker = keyed_node(&h);
    let sealed_with = sealing_id(&maker, &keyed_scope()).await;
    let reader = keyed_node(&h);
    reader
        .manager
        .opening_key(&sealed_with)
        .await
        .expect("the key is enabled");
    *h.provider.unwrap_failure.lock().expect("not poisoned") = Some(refusal());

    h.advance(CACHE_TTL.saturating_sub(MILLI));
    reader
        .manager
        .opening_key(&sealed_with)
        .await
        .expect("still cached");
    h.advance(MILLI);
    let shredded = reader.manager.opening_key(&sealed_with).await.map(|_| ());

    assert!(
        matches!(&shredded, Err(DekError::Provider(failure)) if *failure == refusal()),
        "{shredded:?}"
    );
}

#[tokio::test]
async fn a_scope_is_held_until_its_dek_reaches_the_age_and_dropped_at_the_next_pass_after() {
    let h = standard();
    for op in ["a/1", "a/2", "a/3"] {
        sealing_id(&h.node, &scope(op)).await;
    }

    h.advance(MAX_AGE.saturating_sub(MILLI));
    sealing_id(&h.node, &scope("a/4")).await;
    assert_eq!(h.node.manager.scopes_held(), 4, "none is aged yet");
    h.advance(MILLI);
    sealing_id(&h.node, &scope("a/5")).await;

    assert_eq!(
        h.node.manager.scopes_held(),
        2,
        "the three aged scopes are gone, the one just under the age and the new one stay"
    );
}

#[tokio::test]
async fn a_scope_whose_dek_served_its_last_use_is_dropped_at_the_next_pass() {
    let h = Harness::new(policy_of(1, 100, &default_caps()));
    sealing_id(&h.node, &scope("a/1")).await;
    assert_eq!(h.node.manager.scopes_held(), 1);

    sealing_id(&h.node, &scope("a/2")).await;

    assert_eq!(h.node.manager.scopes_held(), 1);
}

#[tokio::test]
async fn a_scope_the_provider_could_not_make_a_dek_for_leaves_nothing_held() {
    let h = standard();
    h.provider.refuse_new.store(true, Ordering::SeqCst);
    sealing_key_error(&h.node, &scope("a/1")).await;
    h.provider.refuse_new.store(false, Ordering::SeqCst);

    sealing_id(&h.node, &scope("a/2")).await;

    assert_eq!(h.node.manager.scopes_held(), 1);
}

async fn sealing_key_error(node: &Node, scope: &DekScope) {
    node.manager
        .sealing_key(scope)
        .await
        .map(|_| ())
        .expect_err("refused");
}

#[tokio::test]
async fn the_scopes_held_are_no_more_than_the_cache_holds_and_the_oldest_dek_goes_first() {
    let h = Harness::new(policy_of(1_000, 2, &default_caps()));
    let first = sealing_id(&h.node, &scope("a/1")).await;
    h.advance(MILLI);
    sealing_id(&h.node, &scope("a/2")).await;
    h.advance(MILLI);
    let third = sealing_id(&h.node, &scope("a/3")).await;

    assert_eq!(h.node.manager.scopes_held(), 2);
    assert_eq!(sealing_id(&h.node, &scope("a/3")).await, third);
    assert_ne!(
        sealing_id(&h.node, &scope("a/1")).await,
        first,
        "the oldest was dropped, so its scope makes a DEK again"
    );
}

#[tokio::test]
async fn the_plain_dek_of_an_idle_scope_is_dropped_and_cleared_once_its_age_and_the_cache_ttl_passed()
 {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/1"))
        .await
        .expect("a DEK");
    let weak = Arc::downgrade(&sealing.key);
    drop(sealing);
    assert!(weak.upgrade().is_some(), "the node holds its current DEK");

    h.advance(CACHE_TTL);
    sealing_id(&h.node, &scope("a/2")).await;

    assert!(
        weak.upgrade().is_none(),
        "no caller holds it and neither the scopes nor the cache do"
    );
}

#[tokio::test]
async fn a_first_opener_that_fails_leaves_the_waiting_one_to_ask_again_and_nothing_is_poisoned() {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));
    let gate = h.store.hold_gets();
    h.store.fail_next_get.store(true, Ordering::SeqCst);
    let mut first = Box::pin(other.manager.opening_key(&sealing.dek_id));
    let mut second = Box::pin(other.manager.opening_key(&sealing.dek_id));
    assert!(polled_once(&mut first).await.is_pending());
    assert!(polled_once(&mut second).await.is_pending());
    assert_eq!(h.store.get_count(), 1, "the second waits for the first");

    gate.release.notify_one();
    gate.release.notify_one();
    let failed = first.await.map(|_| ());
    let opened = second.await.expect("the waiter asks again and is served");
    let cached = other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("cached");

    assert!(
        matches!(failed, Err(DekError::Store(BackendError::Conflict { .. }))),
        "{failed:?}"
    );
    assert_eq!(opened.as_bytes(), sealing.key.as_bytes());
    assert_eq!(cached.as_bytes(), sealing.key.as_bytes());
    assert_eq!(
        h.store.get_count(),
        2,
        "one read each, none for the cache hit"
    );
    assert_eq!(h.provider.unwraps.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn queued_openings_of_a_dek_the_provider_refuses_each_ask_it_once_and_the_refusal_poisons_nothing()
 {
    let h = standard();
    let sealing = h
        .node
        .manager
        .sealing_key(&scope("a/B"))
        .await
        .expect("a DEK");
    let other = h.other_node(policy_of(1_000, 100, &default_caps()));
    *h.provider.unwrap_failure.lock().expect("not poisoned") = Some(refusal());
    let gate = h.store.hold_gets();
    let mut openings: Vec<_> = (0..3)
        .map(|_| Box::pin(other.manager.opening_key(&sealing.dek_id)))
        .collect();
    for opening in &mut openings {
        assert!(polled_once(opening).await.is_pending());
    }

    let mut failures = Vec::new();
    for opening in openings {
        gate.release.notify_one();
        failures.push(opening.await.map(|_| ()));
    }
    *h.provider.unwrap_failure.lock().expect("not poisoned") = None;
    gate.release.notify_one();
    let later = other
        .manager
        .opening_key(&sealing.dek_id)
        .await
        .expect("opens");

    for failure in &failures {
        assert!(
            matches!(failure, Err(DekError::Provider(refused)) if *refused == refusal()),
            "{failure:?}"
        );
    }
    assert_eq!(failures.len(), 3);
    assert_eq!(
        h.provider.unwraps.load(Ordering::SeqCst),
        4,
        "three refused and one served"
    );
    assert_eq!(later.as_bytes(), sealing.key.as_bytes());
}
