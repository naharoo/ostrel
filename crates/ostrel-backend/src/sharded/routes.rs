use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::{CallId, Slot};

use crate::types::{CallSelector, Channel, dedup_hash};
use crate::{BackendError, Result, ShardIndex, SlotMap};

/// The slot a call selector names.
pub(crate) fn slot_of_selector(selector: &CallSelector) -> Slot {
    match selector {
        CallSelector::CallId(call_id) => call_id.slot(),
        CallSelector::IdempotencyKey { key, .. } => slot_of_key(key),
    }
}

pub(crate) fn slot_of_key(key: &str) -> Slot {
    Slot::of_key_hash(&dedup_hash(key))
}

/// Which shards a subscription to `channel` is made on: a call's shard for a call, the home shard for what is
/// published there alone, every shard for what any shard publishes.
pub(crate) fn subscribe_shards(map: SlotMap, channel: &Channel) -> Vec<ShardIndex> {
    match channel {
        Channel::Call(call_id) => vec![map.shard_of(call_id.slot())],
        Channel::Contracts | Channel::Membership => vec![map.home_shard()],
        Channel::Queue { .. } | Channel::Node(_) => map.shards().collect(),
    }
}

/// Where a notice on `channel` is published.
pub(crate) fn notify_shard(map: SlotMap, channel: &Channel) -> ShardIndex {
    match channel {
        Channel::Call(call_id) => map.shard_of(call_id.slot()),
        Channel::Contracts | Channel::Membership | Channel::Queue { .. } | Channel::Node(_) => {
            map.home_shard()
        }
    }
}

/// The positions of `items` by the shard of their call, each shard's positions in order.
pub(crate) fn positions_by_shard<T>(
    map: SlotMap,
    items: &[T],
    call_of: impl Fn(&T) -> CallId,
) -> BTreeMap<ShardIndex, Vec<usize>> {
    let mut grouped: BTreeMap<ShardIndex, Vec<usize>> = BTreeMap::new();
    for (position, item) in items.iter().enumerate() {
        grouped
            .entry(map.shard_of(call_of(item).slot()))
            .or_default()
            .push(position);
    }
    grouped
}

/// Puts the answers a shard gave for `positions` back where their questions were asked.
pub(crate) fn place<A>(
    answers: &mut [Option<A>],
    positions: &[usize],
    given: Vec<A>,
) -> Result<()> {
    if given.len() != positions.len() {
        return Err(BackendError::Internal {
            source: format!(
                "a shard answered {} of the {} questions it was asked",
                given.len(),
                positions.len()
            )
            .into(),
        });
    }
    for (position, answer) in positions.iter().zip(given) {
        if let Some(slot) = answers.get_mut(*position) {
            *slot = Some(answer);
        }
    }
    Ok(())
}

pub(crate) fn all_placed<A>(answers: Vec<Option<A>>) -> Result<Vec<A>> {
    answers
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| BackendError::Internal {
            source: "a question was left without an answer".into(),
        })
}
