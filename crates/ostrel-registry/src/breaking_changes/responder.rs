use std::collections::BTreeSet;

use ostrel_gateway_proto::identifiers::OpId;

use super::{BreakingChange, ContractDescriptors, check_breaking_changes};
use crate::op_policy::NonEmpty;

/// Why a responder's contract cannot serve the ops it registers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("incompatible contract: {violations}")]
pub struct IncompatibleContract {
    violations: NonEmpty<ResponderViolation>,
}

impl IncompatibleContract {
    /// Never empty: the registered ops missing from either contract in registration order, then, when the
    /// contracts are incompatible both ways, the breaking changes from the responder's contract to the
    /// latest revision followed by those from the latest revision to the responder's contract.
    pub fn violations(&self) -> &[ResponderViolation] {
        self.violations.as_slice()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResponderViolation {
    #[error("op {0} is not in the latest revision")]
    OpNotInLatest(OpId),
    #[error("op {0} is not in the responder's contract")]
    OpNotInResponder(OpId),
    /// A breaking change from the responder's contract to the latest revision.
    #[error("as an older revision: {0}")]
    BreakingAsOlder(BreakingChange),
    /// A breaking change from the latest revision to the responder's contract.
    #[error("as a newer revision: {0}")]
    BreakingAsNewer(BreakingChange),
}

/// Accepts a responder's contract when every registered op exists in both contracts and the responder's
/// contract is an older compatible revision or a newer additive one. Ops in neither direction are in use, so
/// an op one side lacks and the responder does not register never counts against it.
pub fn check_responder_compatibility(
    latest: &ContractDescriptors,
    responder: &ContractDescriptors,
    registered_ops: &[OpId],
) -> Result<(), IncompatibleContract> {
    let mut violations: Vec<ResponderViolation> = registered_ops
        .iter()
        .filter_map(|op| missing_op_violation(op, latest, responder))
        .collect();

    let no_ops_in_use = BTreeSet::new();
    let as_older = check_breaking_changes(responder, latest, &no_ops_in_use);
    let as_newer = check_breaking_changes(latest, responder, &no_ops_in_use);
    if let (Err(as_older), Err(as_newer)) = (as_older, as_newer) {
        violations.extend(
            as_older
                .as_slice()
                .iter()
                .cloned()
                .map(ResponderViolation::BreakingAsOlder),
        );
        violations.extend(
            as_newer
                .as_slice()
                .iter()
                .cloned()
                .map(ResponderViolation::BreakingAsNewer),
        );
    }

    NonEmpty::new(violations).map_or(Ok(()), |violations| {
        Err(IncompatibleContract { violations })
    })
}

fn missing_op_violation(
    op: &OpId,
    latest: &ContractDescriptors,
    responder: &ContractDescriptors,
) -> Option<ResponderViolation> {
    if latest.op(op).is_none() {
        Some(ResponderViolation::OpNotInLatest(op.clone()))
    } else if responder.op(op).is_none() {
        Some(ResponderViolation::OpNotInResponder(op.clone()))
    } else {
        None
    }
}

#[cfg(test)]
#[path = "responder_test.rs"]
mod responder_test;
