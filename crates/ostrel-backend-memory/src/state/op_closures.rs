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
        let taken = ops.clone().into_iter().any(|op| {
            self.closed
                .get(&op)
                .is_some_and(|closure| closure.by != *owner && closure.lease_ends_at > now)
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

    /// How admission of `op` stands at `now`: a closure whose lease has passed stays until it is reopened, taken over
    /// or cleared, so that an admission can tell it from an op nobody closed.
    pub(crate) fn state_of(&self, op: &OpId, now: Ts) -> OpClosureState {
        match self.closed.get(op) {
            None => OpClosureState::Open,
            Some(closure) if closure.lease_ends_at > now => OpClosureState::Closed,
            Some(_) => OpClosureState::Lapsed,
        }
    }

    pub(crate) fn clear_lapsed(&mut self, ops: impl IntoIterator<Item = OpId>, now: Ts) {
        for op in ops {
            if self.state_of(&op, now) == OpClosureState::Lapsed {
                self.closed.remove(&op);
            }
        }
    }

    pub(crate) fn clear(&mut self, ops: impl IntoIterator<Item = OpId>) {
        for op in ops {
            self.closed.remove(&op);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpClosureState {
    Open,
    Closed,
    Lapsed,
}

#[cfg(test)]
#[path = "op_closures_test.rs"]
mod op_closures_test;
