//! The breaking-change check between two revisions of a contract, and the compatibility of a responder's
//! contract with the latest revision.

mod change;
mod contract;
mod element_path;
mod enums;
mod field_type;
mod messages;
mod reachability;
mod responder;
mod rule;
mod services;

#[cfg(test)]
mod test_support;

use std::collections::BTreeSet;

use ostrel_proto::identifiers::OpId;

pub use change::{BreakingChange, BreakingChangeKind, BreakingChanges};
pub use contract::{ContractDescriptors, ReadContractError};
pub use element_path::ElementPath;
pub use field_type::{FieldCardinality, FieldType, OneofMembership, ScalarType};
pub use responder::{IncompatibleContract, ResponderViolation, check_responder_compatibility};
pub use rule::BreakingRule;

use enums::enum_changes;
use messages::message_changes;
use reachability::reachable_types;
use services::op_changes;

/// A new revision without breaking changes, with the ops it removes, which are allowed and recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compatible {
    removed_ops: Vec<OpId>,
}

impl Compatible {
    /// In `OpId` order.
    pub fn removed_ops(&self) -> &[OpId] {
        &self.removed_ops
    }
}

/// The ops of `old` that `new` no longer has, in `OpId` order. Their removal is breaking only while they are in
/// use, which the caller learns from the Backend.
pub fn removed_ops(old: &ContractDescriptors, new: &ContractDescriptors) -> Vec<OpId> {
    old.ops()
        .filter(|op| new.op(op).is_none())
        .cloned()
        .collect()
}

/// Every breaking change from `old` to `new`. `ops_in_use` are the ops with live registrations or
/// non-terminal calls; removing one of them is `RPC_DELETED`.
///
/// Messages and enums are compared when they are reachable in `old` from an op that `new` keeps or that is
/// in use: the types only a removed, unused op reached go with it.
pub fn check_breaking_changes(
    old: &ContractDescriptors,
    new: &ContractDescriptors,
    ops_in_use: &BTreeSet<OpId>,
) -> Result<Compatible, BreakingChanges> {
    let mut changes: Vec<BreakingChange> = old
        .op_entries()
        .flat_map(|(op, old_op)| op_changes(op, old_op, new.op(op), ops_in_use))
        .collect();

    let roots: Vec<OpId> = old
        .ops()
        .filter(|op| new.op(op).is_some() || ops_in_use.contains(*op))
        .cloned()
        .collect();
    let reachable = reachable_types(old, &roots);
    let new_pool = new.pool();
    for (name, message) in &reachable.messages {
        changes.extend(message_changes(
            message,
            new_pool.get_message_by_name(name).as_ref(),
        ));
    }
    for (name, enumeration) in &reachable.enums {
        changes.extend(enum_changes(
            enumeration,
            new_pool.get_enum_by_name(name).as_ref(),
        ));
    }

    match BreakingChanges::new(changes) {
        Some(breaking) => Err(breaking),
        None => Ok(Compatible {
            removed_ops: removed_ops(old, new),
        }),
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
