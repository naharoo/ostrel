use std::fmt;
use std::ops::Range;

use ostrel_gateway_proto::identifiers::{SLOT_COUNT, Slot};

/// Why a set of shards cannot be given slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SlotMapError {
    #[error("a deployment needs at least one shard")]
    NoShards,
    #[error("{found} shards is more than the {SLOT_COUNT} slots there are to share")]
    MoreShardsThanSlots { found: u16 },
}

/// How many shards a deployment has: from one to one per slot. It is fixed for a deployment; changing it moves
/// slots between shards and is a change of layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShardCount(u16);

impl ShardCount {
    pub fn new(shards: u16) -> Result<Self, SlotMapError> {
        match shards {
            0 => Err(SlotMapError::NoShards),
            1..=SLOT_COUNT => Ok(Self(shards)),
            found => Err(SlotMapError::MoreShardsThanSlots { found }),
        }
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

/// The position of a shard among the shards of a deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShardIndex(u16);

impl ShardIndex {
    pub fn new(index: u16) -> Self {
        Self(index)
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

impl fmt::Display for ShardIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Which shard holds each slot: the slots divided into one contiguous range per shard, the ranges differing in
/// width by at most one, from the shard count alone. Every process of a deployment derives the same map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotMap {
    shards: ShardCount,
}

impl SlotMap {
    pub fn new(shards: ShardCount) -> Self {
        Self { shards }
    }

    pub fn shard_count(&self) -> ShardCount {
        self.shards
    }

    /// The shards in order.
    pub fn shards(&self) -> impl Iterator<Item = ShardIndex> + use<> {
        (0..self.shards.0).map(ShardIndex)
    }

    pub fn shard_of(&self, slot: Slot) -> ShardIndex {
        let scaled = u32::from(slot.get()) * u32::from(self.shards.0) / u32::from(SLOT_COUNT);
        ShardIndex(u16::try_from(scaled).unwrap_or(u16::MAX))
    }

    /// The shard that holds what belongs to no call: contracts, keys, the audit log and node records.
    pub fn home_shard(&self) -> ShardIndex {
        self.shard_of(Slot::HOME)
    }

    /// The slots `shard` holds, or none if the map has no such shard.
    pub fn slots_of(&self, shard: ShardIndex) -> Option<Range<u16>> {
        if shard.0 >= self.shards.0 {
            return None;
        }
        Some(self.first_slot_of(shard.0)..self.first_slot_of(shard.0 + 1))
    }

    fn first_slot_of(&self, shard: u16) -> u16 {
        let shards = u32::from(self.shards.0);
        let first = (u32::from(shard) * u32::from(SLOT_COUNT)).div_ceil(shards);
        u16::try_from(first).unwrap_or(SLOT_COUNT)
    }
}

#[cfg(test)]
#[path = "slot_map_test.rs"]
mod slot_map_test;
