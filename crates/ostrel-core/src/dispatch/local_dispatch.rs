//! The seats of this node a dispatch may claim for in the same Backend step that queues the call.

use std::time::Duration;

use ostrel_backend::types::{ClaimId, Invocation, LocalClaim};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_values::NodeId;

use super::DispatchableCall;
use crate::local_seats::{LocalSeats, ReservedSeat};

/// The seats of a node and the lease its claims for them are made under.
#[derive(Clone, Copy)]
pub(super) struct LocalDispatch<'a> {
    pub(super) seats: &'a LocalSeats,
    pub(super) lease_ttl: Duration,
}

/// The seat a call may be claimed for, whose room for the invocation is already taken, and the claim to make.
pub(super) struct LocalStep {
    seat: ReservedSeat,
    pub(super) claim: LocalClaim,
}

impl LocalDispatch<'_> {
    /// The claim of one invocation of `op` for the next seat of `group` that has room for it; none where no
    /// seat serves it or none can take it, so that nothing is claimed that could not be handed over.
    pub(super) fn step_for(
        &self,
        op: &OpId,
        group: &GroupName,
        node_id: NodeId,
    ) -> Option<LocalStep> {
        let seat = self.seats.reserve(op, group)?;
        let claim = LocalClaim {
            claim_id: ClaimId::generate(),
            reg_id: seat.reg_id(),
            session_id: seat.session_id().clone(),
            node_id,
            lease_ttl: self.lease_ttl,
        };
        Some(LocalStep { seat, claim })
    }
}

impl LocalStep {
    /// Hands the invocation the Backend claimed to the seat it was claimed for, in the room taken for it.
    pub(super) fn hand_over(self, call: &DispatchableCall, invocation: Invocation) {
        let reg_id = self.claim.reg_id;
        if let Err(closed) = self.seat.deliver(invocation) {
            call.log_context().span().in_scope(|| {
                tracing::warn!(%reg_id, %closed, "a claimed invocation was not handed to its seat; its lease ends the attempt");
            });
        }
    }
}

#[cfg(test)]
#[path = "local_dispatch_test.rs"]
mod local_dispatch_test;
