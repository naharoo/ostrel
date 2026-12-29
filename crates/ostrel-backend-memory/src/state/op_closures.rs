use std::collections::BTreeMap;

use ostrel_backend::types::{ClosureOwner, OpsClosing};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::Ts;

/// The ops this shard refuses to admit calls of, because the contract that has them is being deleted: who closed
/// each and until when.
#[derive(Debug, Default)]
pub(crate) struct OpClosuresState {
    closed: BTreeMap<OpId, Closure>,
}

#[derive(Debug)]
struct Closure {
    by: ClosureOwner,
    lease_ends_at: Ts,
}

impl OpClosuresState {
    /// Closes every op for `owner`, unless another owner has one closed within its lease: then nothing changes.
    pub(crate) fn close(
        &mut self,
        owner: &ClosureOwner,
        ops: impl IntoIterator<Item = OpId> + Clone,
        lease_ends_at: Ts,
        now: Ts,
    ) -> OpsClosing {
        self.closed.retain(|_, closure| closure.lease_ends_at > now);
        let taken = ops.clone().into_iter().any(|op| {
            self.closed
                .get(&op)
                .is_some_and(|closure| closure.by != *owner)
        });
        if taken {
            return OpsClosing::Occupied;
        }
        for op in ops {
            self.closed.insert(
                op,
                Closure {
                    by: owner.clone(),
                    lease_ends_at,
                },
            );
        }
        OpsClosing::Closed
    }

    pub(crate) fn is_closed_for(
        &self,
        owner: &ClosureOwner,
        ops: impl IntoIterator<Item = OpId>,
        now: Ts,
    ) -> bool {
        ops.into_iter().all(|op| {
            self.closed
                .get(&op)
                .is_some_and(|closure| closure.by == *owner && closure.lease_ends_at > now)
        })
    }

    pub(crate) fn reopen(&mut self, owner: &ClosureOwner, ops: impl IntoIterator<Item = OpId>) {
        for op in ops {
            if self
                .closed
                .get(&op)
                .is_some_and(|closure| closure.by == *owner)
            {
                self.closed.remove(&op);
            }
        }
    }

    /// Whether admissions of `op` are refused at `now`.
    pub(crate) fn refuses(&self, op: &OpId, now: Ts) -> bool {
        self.closed
            .get(op)
            .is_some_and(|closure| closure.lease_ends_at > now)
    }
}

#[cfg(test)]
#[path = "op_closures_test.rs"]
mod op_closures_test;
