//! The ops of the latest revisions, as the control plane lists them: what their contracts declare, what the
//! node's config makes of them, and the groups serving each now.

use std::sync::Arc;

use ostrel_backend::types::{GroupInfo, Page, Paged, RevisionNumber};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp, LoadedRevision};
use ostrel_registry::op_policy::EffectiveOpPolicy;
use ostrel_values::NodeId;

use crate::key_paging::page_by_key;

/// An op of a latest revision as the Admin API shows it.
#[derive(Debug, Clone)]
pub struct OpView {
    pub id: OpId,
    pub contract: ContractPackage,
    pub revision: RevisionNumber,
    pub pattern: ExchangePattern,
    pub deprecated: bool,
    /// Why the op is invalid under the node's config; empty for a valid op.
    pub invalid_reasons: Vec<String>,
    /// Absent when the op's options no longer read into a policy.
    pub policy: Option<EffectiveOpPolicy>,
    pub groups: Vec<GroupInfo>,
}

fn view(revision: &LoadedRevision, op: &LoadedOp, groups: Vec<GroupInfo>) -> OpView {
    OpView {
        id: op.id().clone(),
        contract: revision.meta().package.clone(),
        revision: revision.meta().revision,
        pattern: op.pattern(),
        deprecated: op.is_deprecated(),
        invalid_reasons: op.validity().invalid_reason_texts(),
        policy: op.policy().cloned(),
        groups,
    }
}

/// The page of ops that follows `page.after`, in op id order.
pub async fn list_ops(
    latest: &LatestRevisions,
    backend: &dyn Backend,
    asker: &NodeId,
    page: &Page,
) -> Result<Paged<OpView>, BackendError> {
    let ops: Vec<(Arc<LoadedRevision>, LoadedOp)> = latest
        .contracts()
        .into_iter()
        .flat_map(|revision| {
            let ops: Vec<LoadedOp> = revision.ops().cloned().collect();
            ops.into_iter().map(move |op| (Arc::clone(&revision), op))
        })
        .collect();
    let paged = page_by_key(ops, |(_, op)| op.id().to_string(), page);
    let mut items = Vec::with_capacity(paged.items.len());
    for (revision, op) in &paged.items {
        let groups = backend.members(op.id(), asker).await?;
        items.push(view(revision, op, groups));
    }
    Ok(Paged {
        items,
        next: paged.next,
    })
}

/// The op `id` of the latest revisions, if one declares it.
pub async fn find_op(
    latest: &LatestRevisions,
    backend: &dyn Backend,
    asker: &NodeId,
    id: &OpId,
) -> Result<Option<OpView>, BackendError> {
    let found = latest
        .contracts()
        .into_iter()
        .find_map(|revision| revision.op(id).cloned().map(|op| (revision, op)));
    let Some((revision, op)) = found else {
        return Ok(None);
    };
    let groups = backend.members(id, asker).await?;
    Ok(Some(view(&revision, &op, groups)))
}

#[cfg(test)]
#[path = "op_listing_test.rs"]
mod op_listing_test;
