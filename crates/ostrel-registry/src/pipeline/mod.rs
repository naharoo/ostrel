//! The contract check and push pipeline. Both run the same steps in order and stop at the first that fails:
//! parse, ownership, link, naming, options, semantic rules, CEL, caps, servability and the breaking-change
//! check against the latest revision; a push then writes the revision with optimistic concurrency.

/// A list of the errors one step found, never empty.
macro_rules! error_list {
    ($(#[$doc:meta])* $name:ident of $item:ty) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, thiserror::Error)]
        #[error("{errors}")]
        pub struct $name {
            errors: $crate::op_policy::NonEmpty<$item>,
        }

        impl $name {
            /// `None` when `errors` is empty.
            pub(crate) fn new(errors: Vec<$item>) -> Option<Self> {
                $crate::op_policy::NonEmpty::new(errors).map(|errors| Self { errors })
            }

            /// Never empty.
            pub fn as_slice(&self) -> &[$item] {
                self.errors.as_slice()
            }
        }
    };
}

mod breaking;
mod deletion;
mod expressions;
mod linked;
mod naming;
mod ownership;
mod problem;
mod report;
mod request;

#[cfg(test)]
pub(crate) mod test_support;

use std::collections::HashSet;
use std::sync::Arc;

use bytes::Bytes;
use ostrel_backend::types::{PutRevision, RevisionWrite};
use ostrel_backend::{Backend, BackendError, Clock, system_time};
use ostrel_config::OwnershipRule;
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};

pub use deletion::{ContractDeleted, DeleteError, delete_contract};
pub use expressions::{CelError, CelErrors};
pub use linked::{LinkError, LinkedContract};
pub use naming::{NamingError, NamingErrors};
pub use ostrel_auth::control::{ControlPrincipal, ControlRole};
pub use ostrel_backend::types::{RevisionNumber, Seq};
pub use ownership::{Ownership, OwnershipError, OwnershipRuleError};
pub use problem::{ContractProblem, PipelineErrorKind};
pub use report::{CheckReport, PushReport, PushWarning, RevisionChange};
pub use request::{PushMode, PushRequest};

use breaking::{BreakingVerdict, judge, ops_in_use};
use expressions::compile_contract_expressions;
use linked::{link_canonical, parse};
use naming::check_naming;

use crate::ContractRules;
use crate::breaking_changes::{
    BreakingChanges, ContractDescriptors, ReadContractError, removed_ops,
};
use crate::contract_descriptor::ElementPath;
use crate::contract_ops::{ContractOp, OptionsError, read_contract_ops};
use crate::latest_revisions::{LatestRevisions, LoadedRevision, Snapshot};
use crate::op_policy::CapsExceeded;
use crate::semantic_rules::{SemanticRule, SemanticRuleErrors};
use crate::servability::UnservableLabel;

error_list!(
    /// Every options error of a contract, each once.
    OptionsErrors of OptionsError
);

error_list!(
    /// Every op of a contract with a value above a cap.
    CapsErrors of OpCapsExceeded
);

error_list!(
    /// Every label of every op that no Listener can serve the op on (`NOT_SERVABLE`).
    NotServable of UnservableOp
);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{op}: {caps}")]
pub struct OpCapsExceeded {
    pub op: OpId,
    pub caps: CapsExceeded,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: NOT_SERVABLE: {unservable}")]
pub struct UnservableOp {
    pub op: OpId,
    /// The `expose` option that exposes the label.
    pub path: ElementPath,
    pub unservable: UnservableLabel,
}

/// The step that rejected a check or push, with what it found.
#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    /// The upload does not parse, which is refused before ownership, or does not link, which is refused after it.
    #[error("parse and link: {0}")]
    Link(#[from] LinkError),
    #[error("ownership: {0}")]
    Ownership(#[from] OwnershipError),
    #[error("naming: {0}")]
    Naming(#[from] NamingErrors),
    #[error("options: {0}")]
    Options(OptionsErrors),
    #[error("{0}")]
    Semantic(#[from] SemanticRuleErrors),
    #[error("CEL: {0}")]
    Cel(#[from] CelErrors),
    #[error("caps: {0}")]
    Caps(CapsErrors),
    #[error("servability: {0}")]
    NotServable(NotServable),
    #[error("{0}")]
    Breaking(BreakingChanges),
    /// The latest stored revision cannot be read to compare with.
    #[error("the latest revision cannot be compared with: {0}")]
    UnreadableLatest(ReadContractError),
    /// Another push wrote between this push's reads and writes twice in a row (HTTP `409`).
    #[error(
        "another push changed the contracts twice while this one ran (change sequence {current}); push again"
    )]
    Conflict { current: Seq },
    #[error("backend: {0}")]
    Backend(#[from] BackendError),
}

/// Checks and pushes contracts for the control plane.
pub struct ContractPipeline {
    rules: Arc<ContractRules>,
    ownership: Ownership,
    clock: Arc<dyn Clock>,
}

/// A contract that passed every step before the breaking-change check.
struct Validated {
    linked: LinkedContract,
    package: ContractPackage,
    warnings: Vec<PushWarning>,
}

impl ContractPipeline {
    pub fn new(
        rules: Arc<ContractRules>,
        ownership: &[OwnershipRule],
        clock: Arc<dyn Clock>,
    ) -> Result<Self, OwnershipRuleError> {
        let ownership = Ownership::compile(ownership, rules.cel())?;
        Ok(Self {
            rules,
            ownership,
            clock,
        })
    }

    /// Runs every step against the latest revisions in the Backend, writing nothing.
    pub async fn check(
        &self,
        backend: &dyn Backend,
        revisions: &LatestRevisions,
        principal: &ControlPrincipal,
        request: &PushRequest,
    ) -> Result<CheckReport, PipelineError> {
        let validated = self.validate(principal, request)?;
        revisions.sync(backend).await?;
        self.check_breaking(backend, &revisions.snapshot(), &validated, request.mode)
            .await
    }

    /// Runs every step, then writes the revision expecting the change sequence it checked against. When another
    /// write got in first, it re-runs the breaking-change check against the new latest revision once, then
    /// gives up with [`PipelineError::Conflict`]. Content equal to the latest revision writes nothing. A revision it
    /// wrote is the node's latest when the push returns, so a responder registering at once is not refused for
    /// want of it, unless the node could not read it back: the write happened and must not be reported as failed,
    /// so the push is still `Ok(Written)`, a warning names the revision, and the node follows it at its next
    /// sync.
    pub async fn push(
        &self,
        backend: &dyn Backend,
        revisions: &LatestRevisions,
        principal: &ControlPrincipal,
        request: &PushRequest,
    ) -> Result<PushReport, PipelineError> {
        let validated = self.validate(principal, request)?;
        let mut rerun = false;
        loop {
            revisions.sync(backend).await?;
            let snapshot = revisions.snapshot();
            let checked = self
                .check_breaking(backend, &snapshot, &validated, request.mode)
                .await?;
            let write = revision_write(&validated, principal, &checked);
            match backend.put_revision(write, snapshot.seq).await? {
                PutRevision::Written { seq, revision } => {
                    if let Err(error) = revisions.sync(backend).await {
                        tracing::warn!(%error, %revision, "the written revision is not yet the node's latest; following the notification");
                    }
                    return Ok(PushReport {
                        revision,
                        change: RevisionChange::Written { seq },
                        checked,
                    });
                }
                PutRevision::Unchanged { revision } => {
                    return Ok(PushReport {
                        revision,
                        change: RevisionChange::Unchanged,
                        checked,
                    });
                }
                PutRevision::SeqMismatch { current } if rerun => {
                    return Err(PipelineError::Conflict { current });
                }
                PutRevision::SeqMismatch { .. } => rerun = true,
            }
        }
    }

    /// The steps that need no Backend, in order: parse, ownership, then link through servability.
    fn validate(
        &self,
        principal: &ControlPrincipal,
        request: &PushRequest,
    ) -> Result<Validated, PipelineError> {
        let canonical = parse(&request.descriptor_set)?;
        self.ownership.authorize(
            principal,
            &request.package,
            request.mode,
            system_time(self.clock.wall_now()),
        )?;
        let linked = link_canonical(canonical, &request.package)?;
        let package = check_naming(&request.package, linked.pool())?;
        let read = read_contract_ops(linked.pool(), &package, self.rules.policy());
        if let Some(errors) = OptionsErrors::new(read.errors) {
            return Err(PipelineError::Options(errors));
        }
        let semantic_warnings = self.rules.check_semantics(&read.ops)?;
        compile_contract_expressions(&read.ops, self.rules.cel())?;
        if let Some(errors) = CapsErrors::new(self.caps_errors(&read.ops)) {
            return Err(PipelineError::Caps(errors));
        }
        if let Some(errors) = NotServable::new(self.unservable(&read.ops)) {
            return Err(PipelineError::NotServable(errors));
        }
        let warnings = semantic_warnings
            .into_iter()
            .map(PushWarning::Semantic)
            .chain(ignored_validate_rules(&read.ops))
            .collect();
        Ok(Validated {
            linked,
            package,
            warnings,
        })
    }

    fn caps_errors(&self, ops: &[ContractOp]) -> Vec<OpCapsExceeded> {
        ops.iter()
            .filter_map(|op| {
                self.rules
                    .policy()
                    .check_caps(op.policy())
                    .err()
                    .map(|caps| OpCapsExceeded {
                        op: op.id().clone(),
                        caps,
                    })
            })
            .collect()
    }

    fn unservable(&self, ops: &[ContractOp]) -> Vec<UnservableOp> {
        ops.iter()
            .flat_map(|op| {
                let expose = ElementPath::option(op.method(), "expose", op.policy().expose.source);
                self.rules
                    .unservable_labels(op)
                    .into_iter()
                    .map(move |unservable| UnservableOp {
                        op: op.id().clone(),
                        path: expose.clone(),
                        unservable,
                    })
            })
            .collect()
    }

    /// Compares with the latest revision of `snapshot`; a contract's first revision has nothing to compare with.
    async fn check_breaking(
        &self,
        backend: &dyn Backend,
        snapshot: &Snapshot,
        validated: &Validated,
        mode: PushMode,
    ) -> Result<CheckReport, PipelineError> {
        let latest = snapshot.contracts.get(&validated.package);
        let verdict = match latest {
            None => BreakingVerdict::default(),
            Some(latest) => {
                let policy = self.rules.policy();
                let old =
                    ContractDescriptors::read(latest.pool().clone(), &validated.package, policy)
                        .map_err(PipelineError::UnreadableLatest)?;
                let new = ContractDescriptors::read(
                    validated.linked.pool().clone(),
                    &validated.package,
                    policy,
                )
                .map_err(PipelineError::UnreadableLatest)?;
                let in_use = ops_in_use(backend, &removed_ops(&old, &new)).await?;
                judge(&old, &new, &in_use, mode).map_err(PipelineError::Breaking)?
            }
        };
        Ok(CheckReport {
            content_hash: validated.linked.canonical().content_hash().clone(),
            previous: latest.map(|latest| latest.meta().revision),
            warnings: newly_unencrypted(&validated.warnings, latest),
            removed_ops: verdict.removed_ops,
            forced_changes: verdict.forced_changes,
        })
    }
}

fn revision_write(
    validated: &Validated,
    principal: &ControlPrincipal,
    checked: &CheckReport,
) -> RevisionWrite {
    let canonical = validated.linked.canonical();
    RevisionWrite {
        package: validated.package.clone(),
        content_hash: canonical.content_hash().clone(),
        descriptor_set: Bytes::copy_from_slice(canonical.as_bytes()),
        pushed_by: principal.subject.clone(),
        forced: checked.is_forced(),
        change_summary: checked.change_summary(),
    }
}

/// The warnings of a push, without `FORWARD_TOKEN_UNENCRYPTED` for an op the node already warned of: one that is
/// valid in the latest revision and forwards its token there, as a node at startup counts it. An op that
/// forwarded its token while invalid was warned of by nobody, so the push that makes it valid warns.
fn newly_unencrypted(
    warnings: &[PushWarning],
    latest: Option<&Arc<LoadedRevision>>,
) -> Vec<PushWarning> {
    let already: HashSet<String> = latest
        .into_iter()
        .flat_map(|revision| revision.ops())
        .filter(|op| {
            op.validity().is_valid() && op.policy().is_some_and(|policy| policy.forward_token.value)
        })
        .map(|op| op.id().to_string())
        .collect();
    warnings
        .iter()
        .filter(|warning| match warning {
            PushWarning::Semantic(violation)
                if violation.rule == SemanticRule::ForwardTokenUnencrypted =>
            {
                let op = violation
                    .path
                    .as_str()
                    .split_once('#')
                    .map_or(violation.path.as_str(), |(op, _)| op);
                !already.contains(op)
            }
            PushWarning::Semantic(_) | PushWarning::ValidateRuleIgnored(_) => true,
        })
        .cloned()
        .collect()
}

/// The `buf.validate` rules the ops' payloads ignore, each once, in element path order.
fn ignored_validate_rules(ops: &[ContractOp]) -> Vec<PushWarning> {
    let mut ignored: Vec<_> = ops
        .iter()
        .flat_map(|op| {
            op.request_schema()
                .ignored_rules()
                .iter()
                .chain(op.response_schema().ignored_rules())
        })
        .cloned()
        .collect();
    ignored.sort();
    ignored.dedup();
    ignored
        .into_iter()
        .map(PushWarning::ValidateRuleIgnored)
        .collect()
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
