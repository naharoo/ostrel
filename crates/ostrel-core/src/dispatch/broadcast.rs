//! The dispatch of a Broadcast: one branch for each group that has a live registration when the membership is read.

use ostrel_backend::types::{
    BranchTarget, CollectRule, DispatchSpec, GroupInfo, Target, Transition,
};
use ostrel_gateway_proto::identifiers::GroupName;

use super::{DispatchError, DispatchableCall, Dispatched, Dispatcher, PreClaimOutcome};
use crate::node_clock::instant_after;

impl Dispatcher<'_> {
    /// Sends the one dispatch that makes a branch of every group of the membership `members`, read once by the
    /// caller, so that a group that registers later is not added. Where no group has a live registration the
    /// call waits or ends like any call that finds none, and where a quorum is above the groups that have one
    /// the call ends `INCOMPLETE` at once, since no branch could make it count. Every invocation leaves its queue at the same instant:
    /// a claim grace from now, and never before the call's wait for a responder is over.
    pub(super) async fn dispatch_broadcast(
        &self,
        call: &DispatchableCall,
        rule: CollectRule,
        members: &[GroupInfo],
    ) -> Result<Dispatched, DispatchError> {
        let groups: Vec<GroupName> = members
            .iter()
            .filter(|info| info.live_registrations > 0)
            .map(|info| info.group.clone())
            .collect();
        if groups.is_empty() {
            return self.no_group_usable(call).await;
        }
        if let CollectRule::Quorum(votes) = rule
            && usize::try_from(votes.get()).map_or(true, |votes| votes > groups.len())
        {
            return self.fail(call, PreClaimOutcome::Incomplete).await;
        }
        let now = self.backend_now(call)?;
        let claimable_until = instant_after(now, self.claim_grace).ok_or(
            DispatchError::QueueExpiryUnrepresentable {
                call_id: call.call_id(),
            },
        )?;
        let queue_expires_at = call.wait_until().max(claimable_until);
        let spec = DispatchSpec {
            prefer: None,
            target: Target::Broadcast {
                branches: groups
                    .iter()
                    .map(|group| BranchTarget {
                        group: group.clone(),
                        span_id: self.span_ids.draw(),
                    })
                    .collect(),
            },
            attempt: call.attempt(),
            queue_expires_at,
            avoid_session: None,
            collect: Some(rule),
        };
        match self.backend.dispatch(&call.call_id(), spec).await? {
            Transition::Applied(_) => Ok(Dispatched::Broadcast {
                groups,
                queue_expires_at,
            }),
            Transition::Stale => Ok(Dispatched::Stale),
        }
    }
}

#[cfg(test)]
#[path = "broadcast_test.rs"]
mod broadcast_test;
