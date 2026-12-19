use std::collections::BTreeSet;

use ostrel_gateway_proto::identifiers::OpId;

use super::contract::ContractOp;
use super::{BreakingChange, BreakingChangeKind};
use crate::contract_descriptor::ElementPath;

/// The breaking changes of an op of the old revision: its removal while in use, or the changes of its
/// signature and dispatch.
pub(super) fn op_changes(
    op: &OpId,
    old: &ContractOp,
    new: Option<&ContractOp>,
    ops_in_use: &BTreeSet<OpId>,
) -> Vec<BreakingChange> {
    let kinds = match new {
        None if ops_in_use.contains(op) => vec![BreakingChangeKind::RpcDeleted],
        None => Vec::new(),
        Some(new) => signature_changes(old, new),
    };
    kinds
        .into_iter()
        .map(|kind| BreakingChange {
            path: ElementPath::op(op),
            kind,
        })
        .collect()
}

fn signature_changes(old: &ContractOp, new: &ContractOp) -> Vec<BreakingChangeKind> {
    let mut kinds = Vec::new();
    if old.request != new.request || old.response != new.response {
        kinds.push(BreakingChangeKind::RpcTypesChanged {
            old_request: old.request.clone(),
            old_response: old.response.clone(),
            new_request: new.request.clone(),
            new_response: new.response.clone(),
        });
    }
    if old.exchange_pattern != new.exchange_pattern {
        kinds.push(BreakingChangeKind::ExchangePatternChanged {
            old: old.exchange_pattern,
            new: new.exchange_pattern,
        });
    }
    if old.dispatch != new.dispatch {
        kinds.push(BreakingChangeKind::DispatchChanged {
            old: old.dispatch,
            new: new.dispatch,
        });
    }
    kinds
}

#[cfg(test)]
#[path = "services_test.rs"]
mod services_test;
