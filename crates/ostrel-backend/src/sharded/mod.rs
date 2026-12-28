//! A Backend made of several shards, each an independent Backend of its own, behind one `Backend`.

mod backend;
mod claim_start;
mod counts;
mod events;
mod layout_agreement;
mod listing;
mod reservation;
mod routes;
mod tagged;

use std::sync::atomic::{AtomicU64, AtomicUsize};

use ostrel_gateway_proto::identifiers::{CallId, Slot};
pub use reservation::RESERVATION_LEASE;

use crate::types::Capabilities;
use crate::{Backend, BackendError, Result, ShardIndex, SlotMap};

/// The shards of a deployment, one Backend each, in the order of their indices, and the map that says which
/// shard holds which slot.
#[derive(Debug)]
pub struct ShardedBackend<B> {
    map: SlotMap,
    shards: Vec<B>,
    capabilities: Capabilities,
    reclaimed: AtomicU64,
    sweep_start: AtomicUsize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ShardedBackendError {
    #[error("the slot map has {expected} shards and {found} backends were given")]
    ShardCount { expected: u16, found: usize },
}

impl<B: Backend> ShardedBackend<B> {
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
        let capabilities = shards
            .iter()
            .map(Backend::capabilities)
            .copied()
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
            });
        Ok(Self {
            map,
            shards,
            capabilities,
            reclaimed: AtomicU64::new(0),
            sweep_start: AtomicUsize::new(0),
        })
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

    fn only_shard(&self) -> bool {
        self.shards.len() == 1
    }
}
