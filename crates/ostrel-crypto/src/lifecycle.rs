use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{Backend, BackendError, Clock, instant_after};
use ostrel_config::{CapsConfig, PayloadEncryptionConfig};
use tokio::sync::Mutex;

use crate::dek_cache::DekCache;
use crate::{DekPlain, DekScope, KeyProvider, ProviderError, ProviderId};

const ONE_DAY: Duration = Duration::from_hours(24);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DekPolicyError {
    #[error("dek_cache.max_entries is zero")]
    NoCacheEntries,
    #[error("the retention of a wrapped DEK is longer than a duration can hold")]
    RetentionOverflow,
}

/// When a DEK is retired, how many a node caches for how long, and how long a wrapped DEK is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DekPolicy {
    max_age: Duration,
    max_uses: u64,
    cache_entries: NonZeroUsize,
    cache_ttl: Duration,
    retention: Duration,
}

impl DekPolicy {
    /// A wrapped DEK is kept for its age, the longest call, the longest a dedup record or a result is kept,
    /// and a day more: longer than any payload that can name it.
    pub fn from_config(
        config: &PayloadEncryptionConfig,
        caps: &CapsConfig,
    ) -> Result<Self, DekPolicyError> {
        let max_age = Duration::from(config.dek_rotation.max_age);
        let longest_kept =
            Duration::from(caps.max_dedup_window).max(Duration::from(caps.max_result_retention));
        let retention = max_age
            .checked_add(Duration::from(caps.max_timeout))
            .and_then(|sum| sum.checked_add(longest_kept))
            .and_then(|sum| sum.checked_add(ONE_DAY))
            .ok_or(DekPolicyError::RetentionOverflow)?;
        let cache_entries = usize::try_from(config.dek_cache.max_entries)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(DekPolicyError::NoCacheEntries)?;
        Ok(Self {
            max_age,
            max_uses: config.dek_rotation.max_uses,
            cache_entries,
            cache_ttl: Duration::from(config.dek_cache.ttl),
            retention,
        })
    }

    pub const fn max_age(&self) -> Duration {
        self.max_age
    }

    pub const fn max_uses(&self) -> u64 {
        self.max_uses
    }

    pub const fn cache_entries(&self) -> NonZeroUsize {
        self.cache_entries
    }

    pub const fn cache_ttl(&self) -> Duration {
        self.cache_ttl
    }

    pub const fn retention(&self) -> Duration {
        self.retention
    }
}

/// Where wrapped DEKs are kept: the Backend, narrowed to the two methods the lifecycle needs.
#[async_trait]
pub trait DekStore: Send + Sync {
    async fn put_dek(&self, dek: WrappedDek) -> Result<(), BackendError>;
    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>, BackendError>;
}

/// A [`DekStore`] that is a Backend.
pub struct BackendDeks(pub Arc<dyn Backend>);

#[async_trait]
impl DekStore for BackendDeks {
    async fn put_dek(&self, dek: WrappedDek) -> Result<(), BackendError> {
        self.0.put_dek(dek).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>, BackendError> {
        self.0.dek(id).await
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DekError {
    #[error("key provider id {id} is not a provider an envelope can name")]
    UnknownProvider { id: u8 },
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error("the Backend failed on a DEK: {0}")]
    Store(#[from] BackendError),
    #[error("no DEK {dek_id} is stored")]
    Unknown { dek_id: String },
    #[error("{dek_id:?} is not a DEK id")]
    MalformedDekId { dek_id: String },
    #[error("a DEK created now would have a time Backend time cannot hold")]
    TimeOutOfRange,
}

impl DekError {
    /// Whether the same need may be met when it is asked again: a provider that is unreachable or a Backend that
    /// did not answer, never a refusal or a DEK that is not there.
    pub const fn is_transient(&self) -> bool {
        match self {
            Self::Provider(failure) => failure.is_transient(),
            Self::Store(BackendError::NotExecuted { .. } | BackendError::Ambiguous { .. }) => true,
            Self::Store(
                BackendError::Conflict { .. }
                | BackendError::Invalid { .. }
                | BackendError::Internal { .. },
            )
            | Self::UnknownProvider { .. }
            | Self::Unknown { .. }
            | Self::MalformedDekId { .. }
            | Self::TimeOutOfRange => false,
        }
    }
}

/// A DEK was created for a scope: what the audit log records, never key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DekCreated {
    pub dek_id: String,
    pub scope: DekScope,
}

/// Told of each DEK after it is stored.
pub type DekCreatedSink = Arc<dyn Fn(DekCreated) + Send + Sync>;

/// The DEK that encrypts now, and whose id the envelope names.
#[derive(Debug, Clone)]
pub struct SealingDek {
    pub dek_id: String,
    pub provider: ProviderId,
    pub key: Arc<DekPlain>,
}

/// Whether a scope has a key of its own at the provider, so that a DEK of it is checked with the provider.
pub type RevalidatedScopes = Arc<dyn Fn(&DekScope) -> bool + Send + Sync>;

/// What a scope holds: its current DEK, if it has one. The slot is locked for as long as the scope's DEK is
/// made or checked, so that scope's needs wait for each other and no other scope's need waits for it.
#[derive(Default)]
struct ScopeSlot {
    current: Mutex<Option<Current>>,
}

/// Holds the id of a DEK being opened: the openings of one DEK queue on it, those of other DEKs do not.
struct OpeningGate {
    gates: Arc<StdMutex<HashMap<String, Arc<Mutex<()>>>>>,
    id: String,
    gate: Arc<Mutex<()>>,
}

impl Drop for OpeningGate {
    fn drop(&mut self) {
        let mut gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::strong_count(&self.gate) == 2 {
            gates.remove(&self.id);
        }
    }
}

struct Current {
    dek_id: String,
    key: Arc<DekPlain>,
    wrapped: WrappedDek,
    created_at: Ts,
    checked_at: Ts,
    uses: u64,
}

/// Creates, rotates and caches the DEKs of one node.
pub struct DekManager {
    provider: Arc<dyn KeyProvider>,
    provider_id: ProviderId,
    store: Arc<dyn DekStore>,
    clock: Arc<dyn Clock>,
    policy: DekPolicy,
    on_created: DekCreatedSink,
    revalidated: Option<RevalidatedScopes>,
    scopes: StdMutex<HashMap<DekScope, Arc<ScopeSlot>>>,
    openings: Arc<StdMutex<HashMap<String, Arc<Mutex<()>>>>>,
    cache: StdMutex<DekCache>,
}

impl DekManager {
    pub fn new(
        provider: Arc<dyn KeyProvider>,
        store: Arc<dyn DekStore>,
        clock: Arc<dyn Clock>,
        policy: DekPolicy,
        on_created: DekCreatedSink,
    ) -> Result<Self, DekError> {
        let provider_id = ProviderId::from_u8(provider.id())
            .ok_or(DekError::UnknownProvider { id: provider.id() })?;
        Ok(Self {
            provider,
            provider_id,
            store,
            clock,
            policy,
            on_created,
            revalidated: None,
            scopes: StdMutex::new(HashMap::new()),
            openings: Arc::new(StdMutex::new(HashMap::new())),
            cache: StdMutex::new(DekCache::new(policy.cache_entries(), policy.cache_ttl())),
        })
    }

    /// A DEK of a scope `scopes` names is checked with the provider (unwrapped again) at most every cache ttl
    /// that it is encrypted with, and retired when the provider refuses it: a key the provider no longer
    /// serves stops sealing within the ttl, not at the DEK's age.
    #[must_use]
    pub fn with_revalidation(mut self, scopes: RevalidatedScopes) -> Self {
        self.revalidated = Some(scopes);
        self
    }

    /// The DEK to encrypt one payload of `scope` with, counted as one use. A scope's first need, and the need
    /// after its DEK reached its age or its uses, creates a DEK that is stored before it is returned. Only the
    /// needs of one scope wait for each other; a slow provider holds back that scope alone.
    pub async fn sealing_key(&self, scope: &DekScope) -> Result<SealingDek, DekError> {
        let slot = self.slot_of(scope);
        let mut current = slot.current.lock().await;
        let now = self.clock.now();
        if let Some(held) = current.as_mut()
            && held.uses < self.policy.max_uses()
            && !self.is_aged(held.created_at, now)
        {
            if self.is_check_due(scope, held.checked_at, now) {
                match self.provider.unwrap(&held.wrapped).await {
                    Ok(_checked) => held.checked_at = now,
                    Err(failure) if failure.is_transient() => return Err(failure.into()),
                    Err(failure) => {
                        *current = None;
                        return Err(failure.into());
                    }
                }
            }
            held.uses += 1;
            return Ok(self.sealing(held));
        }
        let created = self.create(scope, now).await?;
        let sealing = self.sealing(&created);
        *current = Some(created);
        Ok(sealing)
    }

    /// The DEK a stored envelope names: from the cache, else read, unwrapped and cached. The openings of one
    /// DEK that miss together read and unwrap it once; the openings of other DEKs go on beside them.
    pub async fn opening_key(&self, dek_id: &str) -> Result<Arc<DekPlain>, DekError> {
        let id: DekId = dek_id
            .parse()
            .map_err(|_malformed| DekError::MalformedDekId {
                dek_id: dek_id.to_owned(),
            })?;
        if let Some(key) = self.cache().get(dek_id, self.clock.now()) {
            return Ok(key);
        }
        let opening = self.opening_gate(dek_id);
        let _misses = opening.gate.lock().await;
        if let Some(key) = self.cache().get(dek_id, self.clock.now()) {
            return Ok(key);
        }
        let wrapped = self
            .store
            .dek(&id)
            .await?
            .ok_or_else(|| DekError::Unknown {
                dek_id: dek_id.to_owned(),
            })?;
        let key = Arc::new(self.provider.unwrap(&wrapped).await?);
        self.cache()
            .insert(dek_id.to_owned(), Arc::clone(&key), self.clock.now());
        Ok(key)
    }

    fn opening_gate(&self, dek_id: &str) -> OpeningGate {
        let mut gates = self.openings.lock().unwrap_or_else(PoisonError::into_inner);
        let gate = Arc::clone(gates.entry(dek_id.to_owned()).or_default());
        OpeningGate {
            gates: Arc::clone(&self.openings),
            id: dek_id.to_owned(),
            gate,
        }
    }

    /// The slot of `scope`, after the slots that hold nothing a scope can use any more are dropped, and the
    /// oldest is when the slots are as many as the cache holds. A slot someone is waiting on or working in is
    /// never dropped: dropping it would let the scope make a second DEK.
    fn slot_of(&self, scope: &DekScope) -> Arc<ScopeSlot> {
        let now = self.clock.now();
        self.cache().evict_expired(now);
        let mut scopes = self.scopes.lock().unwrap_or_else(PoisonError::into_inner);
        scopes.retain(|_scope, slot| {
            Arc::strong_count(slot) > 1 || !self.is_unusable(slot.as_ref(), now)
        });
        if let Some(slot) = scopes.get(scope) {
            return Arc::clone(slot);
        }
        if scopes.len() >= self.policy.cache_entries().get() {
            let oldest = scopes
                .iter()
                .filter(|(_scope, slot)| Arc::strong_count(slot) == 1)
                .filter_map(|(scope, slot)| {
                    let current = slot.current.try_lock().ok()?;
                    Some((current.as_ref().map(|held| held.created_at), scope))
                })
                .min_by_key(|(created_at, _scope)| *created_at)
                .map(|(_created_at, scope)| scope.clone());
            if let Some(oldest) = oldest {
                scopes.remove(&oldest);
            }
        }
        let slot = Arc::new(ScopeSlot::default());
        scopes.insert(scope.clone(), Arc::clone(&slot));
        slot
    }

    /// Whether a slot holds no DEK, or one that is aged or used up: it is replaced at its scope's next need.
    fn is_unusable(&self, slot: &ScopeSlot, now: Ts) -> bool {
        slot.current.try_lock().is_ok_and(|current| {
            current.as_ref().is_none_or(|held| {
                held.uses >= self.policy.max_uses() || self.is_aged(held.created_at, now)
            })
        })
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, DekCache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_aged(&self, created_at: Ts, now: Ts) -> bool {
        instant_after(created_at, self.policy.max_age()).is_some_and(|retire_at| now >= retire_at)
    }

    fn is_check_due(&self, scope: &DekScope, checked_at: Ts, now: Ts) -> bool {
        self.revalidated.as_ref().is_some_and(|keyed| keyed(scope))
            && instant_after(checked_at, self.policy.cache_ttl()).is_some_and(|due| now >= due)
    }

    fn sealing(&self, held: &Current) -> SealingDek {
        SealingDek {
            dek_id: held.dek_id.clone(),
            provider: self.provider_id,
            key: Arc::clone(&held.key),
        }
    }

    async fn create(&self, scope: &DekScope, now: Ts) -> Result<Current, DekError> {
        let expires_at =
            instant_after(now, self.policy.retention()).ok_or(DekError::TimeOutOfRange)?;
        let (plain, mut wrapped) = self.provider.new_dek(scope).await?;
        wrapped.created_at_unix_us = now.unix_micros();
        wrapped.expires_at_unix_us = expires_at.unix_micros();
        let dek_id = wrapped.dek_id.clone();
        self.store.put_dek(wrapped.clone()).await?;
        let key = Arc::new(plain);
        self.cache().insert(dek_id.clone(), Arc::clone(&key), now);
        (self.on_created)(DekCreated {
            dek_id: dek_id.clone(),
            scope: scope.clone(),
        });
        Ok(Current {
            dek_id,
            key,
            wrapped,
            created_at: now,
            checked_at: now,
            uses: 1,
        })
    }
}

#[cfg(test)]
#[path = "lifecycle_test.rs"]
mod lifecycle_test;
