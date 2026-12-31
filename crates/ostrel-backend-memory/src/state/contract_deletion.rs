use std::collections::BTreeSet;

use ostrel_backend::types::{Channel, ClosureOwner, ContractDeletion, Event, PutRevision, Seq};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::Ts;

use super::State;
use super::contracts::ContractsError;

/// What a deletion under the closure of its ops came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClosedDeletion {
    /// The ops are not all closed for the owner within their lease: nothing was decided.
    Lapsed,
    Done(ContractDeletion),
}

impl State {
    /// Decides the deletion of the contract at `now`, which the caller read once for the whole step: its ops that
    /// are in use name it in the answer, and a deletion that is written is published.
    pub(crate) fn delete_contract(
        &mut self,
        now: Ts,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion, ContractsError> {
        let deletion = self.contracts.delete(package, expect_seq, || {
            let calls = self.calls.in_flight_by_op(now);
            ops.iter()
                .filter(|op| calls.contains_key(*op) || self.membership.serves(op, now))
                .cloned()
                .collect()
        })?;
        if let ContractDeletion::Decided(put) = &deletion {
            self.publish_contract_change(*put);
        }
        Ok(deletion)
    }

    /// As [`Self::delete_contract`], once every op is closed for `owner` within its lease at the same `now`: the
    /// check and the write are one call on one borrow of the state, so nothing runs between them.
    pub(crate) fn delete_contract_under_closure(
        &mut self,
        owner: &ClosureOwner,
        now: Ts,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ClosedDeletion, ContractsError> {
        if !self
            .op_closures
            .is_closed_for(owner, ops.iter().cloned(), now)
        {
            return Ok(ClosedDeletion::Lapsed);
        }
        self.delete_contract(now, package, expect_seq, ops)
            .map(ClosedDeletion::Done)
    }

    /// Publishes `ContractsChanged` when a contract write or deletion advanced the sequence.
    pub(crate) fn publish_contract_change(&mut self, put: PutRevision) {
        match put {
            PutRevision::Written { seq, .. } => self
                .notifications
                .publish(&Channel::Contracts, &Event::ContractsChanged { seq }),
            PutRevision::Unchanged { .. } | PutRevision::SeqMismatch { .. } => {}
        }
    }
}

#[cfg(test)]
#[path = "contract_deletion_test.rs"]
mod contract_deletion_test;
