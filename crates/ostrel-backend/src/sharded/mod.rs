//! A Backend made of several shards, each an independent Backend of its own, behind one `Backend`.

mod anchor;
mod backend;
mod claim_start;
mod contract_deletion;
mod counts;
mod credits;
mod events;
mod group_limits;
mod layout_agreement;
mod lock_retry;
pub use lock_retry::LockRetry;
mod listing;
mod reservation;
mod routes;
#[cfg(feature = "conformance")]
pub(crate) use claim_start::start_shard;
#[cfg(feature = "conformance")]
pub(crate) use routes::slot_of_key;
mod tagged;
mod unanswered;
pub use unanswered::ShardUnanswered;

use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroU32;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, Slot};
use ostrel_values::NodeId;
pub use reservation::RESERVATION_LEASE;

use crate::types::{Capabilities, ClaimId, SlotHoldCursor};
use crate::{Backend, BackendError, Result, ShardIndex, ShardableBackend, SlotMap};

/// What the router can promise: a feature only when every shard has it, and the smallest payload any shard keeps.
fn what_every_shard_has(shards: impl Iterator<Item = Capabilities>) -> Capabilities {
    shards
        .reduce(|all, one| Capabilities {
            native_expiry: all.native_expiry && one.native_expiry,
            notifications: all.notifications && one.notifications,
            durable: all.durable && one.durable,
            multi_node: all.multi_node && one.multi_node,
            max_value_bytes: all.max_value_bytes.min(one.max_value_bytes),
        })
        .unwrap_or(Capabilities {
            native_expiry: false,
            notifications: false,
            durable: false,
            multi_node: false,
            max_value_bytes: 0,
        })
}

/// The shards of a deployment, one Backend each, in the order of their indices, and the map that says which
/// shard holds which slot. A clone is another handle on the same shards and counters, which is how a node serves
/// calls through one handle and reads the health of the shards through another.
#[derive(Debug)]
pub struct ShardedBackend<B> {
    shared: Arc<Shared<B>>,
    lock_retry: LockRetry,
    command_timeout: Duration,
    look_page: NonZeroU32,
}

/// The command timeout a router assumes of its shards until it is told theirs: the default of `backend.redis`.
const ASSUMED_COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

/// How many calls of an op one page of a contract deletion's look at a shard reads.
const DEFAULT_LOOK_PAGE: NonZeroU32 = NonZeroU32::new(256).unwrap();

impl<B> Clone for ShardedBackend<B> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            lock_retry: self.lock_retry.clone(),
            command_timeout: self.command_timeout,
            look_page: self.look_page,
        }
    }
}

impl<B> Deref for ShardedBackend<B> {
    type Target = Shared<B>;

    fn deref(&self) -> &Shared<B> {
        &self.shared
    }
}

#[derive(Debug)]
pub struct Shared<B> {
    map: SlotMap,
    shards: Arc<[B]>,
    capabilities: Capabilities,
    reclaimed: AtomicU64,
    router: NodeId,
    requests: AtomicU64,
    sweep_start: AtomicUsize,
    making: Mutex<BTreeMap<ClaimId, Making>>,
    holders: Mutex<Holders>,
    hold_cursors: Mutex<Vec<Option<SlotHoldCursor>>>,
}

/// How many claim ids a router remembers the shard of; the oldest is forgotten first.
const HOLDERS_KEPT: usize = 8192;

/// The shard each recent claim id was answered from, in the order they were remembered.
#[derive(Debug, Default)]
struct Holders {
    by_claim: BTreeMap<ClaimId, ShardIndex>,
    oldest_first: VecDeque<ClaimId>,
}

/// The sends of one claim id that are on their way: they take turns, so one claim id never has two sends on
/// different shards at once.
#[derive(Debug)]
struct Making {
    turn: Arc<tokio::sync::Mutex<()>>,
    sends: usize,
}

struct MakingClaim<'a> {
    making: &'a Mutex<BTreeMap<ClaimId, Making>>,
    claim_id: ClaimId,
    turn: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for MakingClaim<'_> {
    fn drop(&mut self) {
        let mut making = self.making.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = making.get_mut(&self.claim_id) {
            entry.sends -= 1;
            if entry.sends == 0 {
                making.remove(&self.claim_id);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ShardedBackendError {
    #[error("the slot map has {expected} shards and {found} backends were given")]
    ShardCount { expected: u16, found: usize },
}

impl<B: ShardableBackend> ShardedBackend<B> {
    /// # Errors
    ///
    /// [`ShardedBackendError::ShardCount`] when `shards` is not one Backend for every shard of `map`.
    pub fn new(map: SlotMap, shards: Vec<B>) -> std::result::Result<Self, ShardedBackendError> {
        let expected = map.shard_count().get();
        if shards.len() != usize::from(expected) {
            return Err(ShardedBackendError::ShardCount {
                expected,
                found: shards.len(),
            });
        }
        let capabilities = what_every_shard_has(shards.iter().map(Backend::capabilities).copied());
        Ok(Self::over(map, Arc::from(shards), capabilities))
    }

    fn over(map: SlotMap, shards: Arc<[B]>, capabilities: Capabilities) -> Self {
        let shard_count = shards.len();
        Self {
            shared: Arc::new(Shared {
                map,
                shards,
                capabilities,
                reclaimed: AtomicU64::new(0),
                router: NodeId::generate(),
                requests: AtomicU64::new(0),
                sweep_start: AtomicUsize::new(0),
                making: Mutex::new(BTreeMap::new()),
                holders: Mutex::new(Holders::default()),
                hold_cursors: Mutex::new(vec![None; shard_count]),
            }),
            lock_retry: LockRetry::never(),
            command_timeout: ASSUMED_COMMAND_TIMEOUT,
            look_page: DEFAULT_LOOK_PAGE,
        }
    }

    /// How long each command to a shard is bounded by, which is what a contract deletion derives the lease of its
    /// closures from.
    #[must_use]
    pub fn with_command_timeout(self, command_timeout: Duration) -> Self {
        Self {
            command_timeout,
            ..self
        }
    }

    /// How many calls of an op one page of a contract deletion's look at a shard reads: a look that needs more than
    /// [`ostrel_values::SCAN_PAGES_PER_OP`] pages of an op on a shard is refused as not executed.
    #[must_use]
    pub fn with_look_page(self, look_page: NonZeroU32) -> Self {
        Self { look_page, ..self }
    }

    /// How many sends of the claim id this router has on their way, the one that holds the turn and those waiting
    /// for it.
    #[cfg(feature = "conformance")]
    #[doc(hidden)]
    #[must_use]
    pub fn sends_on_their_way(&self, claim_id: &ClaimId) -> usize {
        self.making
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(claim_id)
            .map_or(0, |making| making.sends)
    }

    /// A router over the same shards that remembers nothing of this one: another node of the deployment, or this
    /// node after a restart.
    #[cfg(feature = "conformance")]
    #[doc(hidden)]
    #[must_use]
    pub fn another_router(&self) -> Self {
        Self::over(self.map, Arc::clone(&self.shards), self.capabilities)
    }

    /// How the router asks again for a group lock another claim holds; by default it asks once.
    #[must_use]
    pub fn with_lock_retry(self, lock_retry: LockRetry) -> Self {
        Self { lock_retry, ..self }
    }

    pub fn shard(&self, index: ShardIndex) -> Option<&B> {
        self.shards.get(usize::from(index.get()))
    }

    pub fn map(&self) -> SlotMap {
        self.map
    }

    fn at(&self, index: ShardIndex) -> Result<&B> {
        self.shard(index).ok_or_else(|| BackendError::Internal {
            source: format!("the router has no shard {index}").into(),
        })
    }

    fn of_slot(&self, slot: Slot) -> Result<&B> {
        self.at(self.map.shard_of(slot))
    }

    fn of_call(&self, call_id: &CallId) -> Result<&B> {
        self.of_slot(call_id.slot())
    }

    fn home(&self) -> Result<&B> {
        self.at(self.map.home_shard())
    }

    fn hold_cursor(&self, shard: usize) -> Option<SlotHoldCursor> {
        self.hold_cursors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(shard)
            .copied()
            .flatten()
    }

    fn set_hold_cursor(&self, shard: usize, cursor: Option<SlotHoldCursor>) {
        if let Some(held) = self
            .hold_cursors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(shard)
        {
            *held = cursor;
        }
    }

    /// Marks the claim id as being made by this router until the returned guard drops. A claim sent again while its
    /// first send is still on its way waits for it: that send may yet land on a shard the resend would pass, and an
    /// id never holds entries on two shards.
    async fn making_claim(&self, claim_id: &ClaimId) -> MakingClaim<'_> {
        let queue = {
            let mut making = self.making.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = making.entry(claim_id.clone()).or_insert_with(|| Making {
                turn: Arc::default(),
                sends: 0,
            });
            entry.sends += 1;
            Arc::clone(&entry.turn)
        };
        let mut making = MakingClaim {
            making: &self.making,
            claim_id: claim_id.clone(),
            turn: None,
        };
        making.turn = Some(queue.lock_owned().await);
        making
    }

    fn holder_of(&self, claim_id: &ClaimId) -> Option<ShardIndex> {
        let holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        holders.by_claim.get(claim_id).copied()
    }

    fn remember_holder(&self, claim_id: &ClaimId, shard: ShardIndex) {
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        if holders.by_claim.insert(claim_id.clone(), shard).is_none() {
            holders.oldest_first.push_back(claim_id.clone());
            if holders.oldest_first.len() > HOLDERS_KEPT
                && let Some(forgotten) = holders.oldest_first.pop_front()
            {
                holders.by_claim.remove(&forgotten);
            }
        }
    }

    fn only_shard(&self) -> bool {
        self.shards.len() == 1
    }
}

#[cfg(test)]
#[path = "capabilities_test.rs"]
mod capabilities_test;
