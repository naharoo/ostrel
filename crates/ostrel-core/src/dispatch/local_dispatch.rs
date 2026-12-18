//! The seats of this node a dispatch may claim for in the same Backend step that queues the call.

use std::time::Duration;

use ostrel_backend::types::{ClaimId, Invocation, LocalClaim};
use ostrel_proto::identifiers::{CallId, GroupName, NodeId, OpId};

use crate::local_seats::{LocalDelivery, LocalSeats};

/// The seats of a node and the lease its claims for them are made under.
#[derive(Clone, Copy)]
pub(super) struct LocalDispatch<'a> {
    pub(super) seats: &'a LocalSeats,
    pub(super) lease_ttl: Duration,
}

impl LocalDispatch<'_> {
    /// The claim of one invocation of `op` for the next seat of `group`; none where no seat serves it.
    pub(super) fn claim_for(
        &self,
        op: &OpId,
        group: &GroupName,
        node_id: NodeId,
    ) -> Option<LocalClaim> {
        let seat = self.seats.pick(op, group)?;
        Some(LocalClaim {
            claim_id: ClaimId::generate(),
            reg_id: seat.reg_id,
            session_id: seat.session_id,
            node_id,
            lease_ttl: self.lease_ttl,
        })
    }

    /// Hands the invocation the Backend claimed to the seat it was claimed for. An invocation no seat takes
    /// stays the Backend's attempt, whose lease redelivers it as it does one never delivered.
    pub(super) fn hand_over(&self, claim: &LocalClaim, call_id: CallId, invocation: Invocation) {
        let reg_id = claim.reg_id;
        if let Err(refused) = self.seats.deliver(LocalDelivery { reg_id, invocation }) {
            tracing::warn!(%call_id, %reg_id, %refused, "a claimed invocation was not handed to its seat; its lease redelivers it");
        }
    }
}

#[cfg(test)]
#[path = "local_dispatch_test.rs"]
mod local_dispatch_test;
