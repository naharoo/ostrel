use std::collections::BTreeSet;
use std::num::NonZeroU32;

use ostrel_backend::types::{CallFilter, CallState, Page, StateFilter};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::OpId;

use super::PushMode;
use crate::breaking_changes::{
    BreakingChange, BreakingChanges, BreakingRule, ContractDescriptors, check_breaking_changes,
    removed_ops,
};

/// The call states that keep an op in use.
const NON_TERMINAL_CALL_STATES: [CallState; 5] = [
    CallState::Admitted,
    CallState::Waiting,
    CallState::Queued,
    CallState::Running,
    CallState::Backoff,
];

/// The ops of `ops` that have a live registration or a non-terminal call.
pub(crate) async fn ops_in_use(
    backend: &dyn Backend,
    ops: &[OpId],
) -> Result<BTreeSet<OpId>, BackendError> {
    let mut in_use = BTreeSet::new();
    for op in ops {
        if is_in_use(backend, op).await? {
            in_use.insert(op.clone());
        }
    }
    Ok(in_use)
}

async fn is_in_use(backend: &dyn Backend, op: &OpId) -> Result<bool, BackendError> {
    if !backend.members(op).await?.is_empty() {
        return Ok(true);
    }
    for state in NON_TERMINAL_CALL_STATES {
        let filter = CallFilter {
            op: Some(op.clone()),
            state: Some(StateFilter::Is(state)),
            ..CallFilter::default()
        };
        let page = Page {
            after: None,
            limit: NonZeroU32::MIN,
        };
        if !backend.calls(filter, page).await?.items.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What the breaking-change check lets through: the ops removed, and the breaking changes a forced push
/// overrode.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BreakingVerdict {
    pub(crate) removed_ops: Vec<OpId>,
    pub(crate) forced_changes: Vec<BreakingChange>,
}

/// Judges `new` against the latest revision `old`. Breaking changes fail a normal push; a forced push overrides
/// them, except `RPC_DELETED`, which removing an op in use always is.
pub(crate) fn judge(
    old: &ContractDescriptors,
    new: &ContractDescriptors,
    ops_in_use: &BTreeSet<OpId>,
    mode: PushMode,
) -> Result<BreakingVerdict, BreakingChanges> {
    let changes = match check_breaking_changes(old, new, ops_in_use) {
        Ok(compatible) => {
            return Ok(BreakingVerdict {
                removed_ops: compatible.removed_ops().to_vec(),
                forced_changes: Vec::new(),
            });
        }
        Err(changes) => changes,
    };
    match mode {
        PushMode::Normal => Err(changes),
        PushMode::Force => {
            let (rpc_deleted, overridable): (Vec<_>, Vec<_>) = changes
                .as_slice()
                .iter()
                .cloned()
                .partition(|change| change.rule() == BreakingRule::RpcDeleted);
            BreakingChanges::new(rpc_deleted).map_or_else(
                || {
                    Ok(BreakingVerdict {
                        removed_ops: removed_ops(old, new),
                        forced_changes: overridable,
                    })
                },
                Err,
            )
        }
    }
}

#[cfg(test)]
#[path = "breaking_test.rs"]
mod breaking_test;
