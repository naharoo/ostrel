//! The contracts and revisions the Admin API lists: the latest revision of each contract the node holds, the
//! history of a contract and one stored revision, each with the ops it declares as the node's config sees them.

use std::sync::Arc;

use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedRevision};
use ostrel_registry::render::render_package;
use ostrel_values::Ts;

pub use ostrel_backend::types::{RevisionMeta, RevisionNumber};

/// A revision of a contract as the Admin API shows it.
#[derive(Debug, Clone)]
pub struct ContractView {
    pub package: ContractPackage,
    pub revision: RevisionNumber,
    pub content_hash: String,
    pub pushed_by: String,
    pub pushed_at: Ts,
    pub forced: bool,
    /// In service and declaration order.
    pub ops: Vec<ContractOp>,
    /// The source of the revision, printed from its descriptors: set where one revision is read, never in a
    /// listing, and none where the revision uses what the printer refuses.
    pub proto: Option<String>,
}

/// An op of a revision as the node's current config sees it.
#[derive(Debug, Clone)]
pub struct ContractOp {
    pub id: OpId,
    pub pattern: ExchangePattern,
    pub deprecated: bool,
    /// Whether calls may use the op under the node's config.
    pub valid: bool,
}

impl From<&LoadedRevision> for ContractView {
    fn from(revision: &LoadedRevision) -> Self {
        let meta = revision.meta();
        Self {
            package: meta.package.clone(),
            revision: meta.revision,
            content_hash: meta.content_hash.as_str().to_owned(),
            pushed_by: meta.pushed_by.clone(),
            pushed_at: meta.pushed_at,
            forced: meta.forced,
            ops: revision
                .ops()
                .map(|op| ContractOp {
                    id: op.id().clone(),
                    pattern: op.pattern(),
                    deprecated: op.is_deprecated(),
                    valid: op.validity().is_valid(),
                })
                .collect(),
            proto: None,
        }
    }
}

/// `view` of `revision` with the source of the revision.
fn with_proto(revision: &LoadedRevision) -> ContractView {
    let mut view = ContractView::from(revision);
    view.proto = render_package(revision.pool(), view.package.as_str()).ok();
    view
}

/// The latest revision of every contract the node holds, in package order.
pub fn list_contracts(latest: &LatestRevisions) -> Vec<ContractView> {
    latest
        .contracts()
        .iter()
        .map(|revision| ContractView::from(revision.as_ref()))
        .collect()
}

/// The latest revision of `package`, if the node holds it.
pub fn find_contract(latest: &LatestRevisions, package: &ContractPackage) -> Option<ContractView> {
    latest
        .contract(package)
        .map(|revision| with_proto(revision.as_ref()))
}

/// Every revision the Backend holds of `package`, oldest first; `None` when it holds none.
pub async fn list_revisions(
    backend: &dyn Backend,
    package: &ContractPackage,
) -> Result<Option<Vec<RevisionMeta>>, BackendError> {
    let revisions = backend.revisions(package).await?;
    Ok((!revisions.is_empty()).then_some(revisions))
}

/// Revision `number` of `package` as the Backend stores it, or `None` where the node cannot read it: the
/// contract is not held, the revision was never pushed or retention removed it, or what is stored does not load.
pub async fn find_revision(
    latest: &LatestRevisions,
    backend: &dyn Backend,
    package: &ContractPackage,
    number: RevisionNumber,
) -> Result<Option<ContractView>, BackendError> {
    let revision: Option<Arc<LoadedRevision>> =
        latest.admitted_revision(backend, package, number).await?;
    Ok(revision.map(|revision| with_proto(revision.as_ref())))
}

#[cfg(test)]
#[path = "contract_listing_test.rs"]
mod contract_listing_test;
