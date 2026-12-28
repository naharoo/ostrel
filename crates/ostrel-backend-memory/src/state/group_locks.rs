use std::collections::HashMap;

use ostrel_backend::types::ClaimId;
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_values::Ts;

/// The locks that let one claim at a time start the limited attempts of an op in a group, on the shard that
/// enforces that group limit.
#[derive(Debug, Default)]
pub(crate) struct GroupLocksState {
    held: HashMap<(OpId, GroupName), (ClaimId, Ts)>,
}

impl GroupLocksState {
    /// Takes the lock for `holder` until `lapses_at`, if nobody else holds it at `now`; asking again as the holder
    /// keeps it and moves its end.
    pub(crate) fn lock(
        &mut self,
        op: &OpId,
        group: &GroupName,
        holder: &ClaimId,
        lapses_at: Ts,
        now: Ts,
    ) -> bool {
        let key = (op.clone(), group.clone());
        if let Some((current, until)) = self.held.get(&key)
            && current != holder
            && *until > now
        {
            return false;
        }
        self.held.insert(key, (holder.clone(), lapses_at));
        true
    }

    pub(crate) fn unlock(&mut self, op: &OpId, group: &GroupName, holder: &ClaimId) {
        let key = (op.clone(), group.clone());
        if self
            .held
            .get(&key)
            .is_some_and(|(current, _)| current == holder)
        {
            self.held.remove(&key);
        }
    }
}

#[cfg(test)]
#[path = "group_locks_test.rs"]
mod group_locks_test;
