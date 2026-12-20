//! Whether a party may attach to a call, see where it stands, or cancel it.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::authz::{AuthzDecision, AuthzDefaultRules, CancelRule, Denial, authorize_attach};
use ostrel_auth::cel::{CallIdentity, CallerIdentity, CelCompiler, CompileError};
use ostrel_backend::types::CallRecord;
use ostrel_config::ListenerConfig;
use ostrel_gateway_proto::identifiers::{CallId, OpId, OpIdError};
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp, LoadedRevision};
use ostrel_registry::op_policy::{EffectiveOpPolicy, SourceLayer};

use crate::admission::caller::Caller;
use crate::admission::op_expressions::resolve_scope;
use crate::admission::op_resolution::ensure_visible_on;
use crate::admission::rejection::Rejection;

/// Why a party may not touch the call it named.
///
/// The party is never told which of these it was, nor that it was any of them: a node answers it exactly as it
/// answers a call that does not exist, so nothing it holds becomes a way to find out that a call id is real.
/// The node logs the reason instead.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum NotAuthorized {
    #[error("the party may not touch call {call_id}: {denial:?}")]
    Denied { call_id: CallId, denial: Denial },
    #[error("the record of call {call_id} names op {named:?}, which is not an op id: {error}")]
    OpNotAnOpId {
        call_id: CallId,
        named: String,
        error: OpIdError,
    },
    /// The listener the party is on does not show the call's op.
    #[error("the listener does not show the op of call {call_id}")]
    OpHidden { call_id: CallId },
    /// The node holds no valid policy for the call's op, so it can evaluate no rule and compute no scope.
    #[error("this node holds no policy for the op of call {call_id}")]
    NoPolicy { call_id: CallId },
    #[error("the authz.cancel of the op of call {call_id} does not compile: {error}")]
    RuleUncompilable {
        call_id: CallId,
        error: CompileError,
    },
    /// The dedup scope of the party asking could not be computed, so neither rule can be evaluated for it.
    #[error("the dedup scope of the party asking about call {call_id} could not be computed")]
    ScopeUnresolved { call_id: CallId },
}

/// Why a party has no dedup scope for an op.
#[derive(Debug, Clone, PartialEq)]
pub enum ScopeRefused {
    /// The listener does not show the op, or the op holds no policy: the party is refused as an `Invoke` of it
    /// would be.
    Op(Rejection),
    /// The op's scope expression failed for the party.
    Unresolved,
}

/// The rules a node applies to a party that names a call it did not necessarily make.
pub struct CallAuthz<'a> {
    latest: &'a LatestRevisions,
    cel: &'a CelCompiler,
    defaults: &'a AuthzDefaultRules,
}

impl<'a> CallAuthz<'a> {
    pub fn new(
        latest: &'a LatestRevisions,
        cel: &'a CelCompiler,
        defaults: &'a AuthzDefaultRules,
    ) -> Self {
        Self {
            latest,
            cel,
            defaults,
        }
    }

    /// Whether a party on `listener` may be shown the call at all: the listener shows the call's op, as it
    /// would for an `Invoke` of it, and an op that can no longer be called is still shown. It comes before
    /// either rule, so a party the rules would allow is refused alike. An op this node does not know is left
    /// to the rules, which refuse it for want of a policy.
    pub fn ensure_seen_on(
        &self,
        listener: &ListenerConfig,
        call_id: CallId,
        record: &CallRecord,
    ) -> Result<(), NotAuthorized> {
        let Ok(op) = record.init.op_id.parse::<OpId>() else {
            return Ok(());
        };
        let Some(revision) = self.latest.contract(op.package()) else {
            return Ok(());
        };
        let Some(loaded) = revision.op(&op) else {
            return Ok(());
        };
        ensure_visible_on(loaded, listener).map_err(|_hidden| NotAuthorized::OpHidden { call_id })
    }

    /// The fixed rule for attaching to a call and for reading where it stands: the Client that made it, or a
    /// party of its non-empty dedup scope. It is independent of the cancel rule, so a cluster that lets nobody
    /// cancel still lets a caller wait for its own call.
    pub fn authorize_attach(
        &self,
        party: &Caller,
        call_id: CallId,
        record: &CallRecord,
    ) -> Result<(), NotAuthorized> {
        let reading = self.read(party, call_id, record)?;
        decided(
            call_id,
            authorize_attach(&reading.asking, &reading.call_identity(call_id, record)),
        )
    }

    /// The op's `authz.cancel`, or the cluster's own rule for an op that sets none. An anonymous party is
    /// denied before any rule is evaluated, so no rule can let one cancel.
    pub fn authorize_cancel(
        &self,
        party: &Caller,
        call_id: CallId,
        record: &CallRecord,
        now: SystemTime,
    ) -> Result<(), NotAuthorized> {
        let reading = self.read(party, call_id, record)?;
        let policy = reading.policy(call_id)?;
        let rule = match policy.authz.cancel.source {
            SourceLayer::Op | SourceLayer::Service => {
                CancelRule::compile_contract(self.cel, &policy.authz.cancel.value)
                    .map_err(|error| NotAuthorized::RuleUncompilable { call_id, error })?
            }
            SourceLayer::Builtin
            | SourceLayer::Cluster
            | SourceLayer::GroupOverride
            | SourceLayer::Caller => self.defaults.cancel().clone(),
        };
        decided(
            call_id,
            rule.authorize(
                &reading.call_identity(call_id, record),
                &reading.asking,
                &reading.op,
                now,
            ),
        )
    }

    /// The dedup scope `party` has for the calls of `op` on `listener`, which is also the scope it names a key
    /// in. Of an `Invoke`'s resolution only what hides an op applies: an op the listener does not show is
    /// refused as one nobody knows. An op that can no longer be called keeps its scope wherever the listener
    /// shows it, so that a call already made stays reachable; one whose options do not read has none.
    pub fn dedup_scope(
        &self,
        party: &Caller,
        op: &OpId,
        listener: &ListenerConfig,
    ) -> Result<String, ScopeRefused> {
        let revision = self
            .latest
            .contract(op.package())
            .ok_or(ScopeRefused::Op(Rejection::UnknownOp))?;
        let loaded = revision
            .op(op)
            .ok_or(ScopeRefused::Op(Rejection::UnknownOp))?;
        ensure_visible_on(loaded, listener).map_err(ScopeRefused::Op)?;
        let policy = loaded
            .policy()
            .ok_or(ScopeRefused::Op(Rejection::OpInvalid))?;
        resolve_scope(policy, party, op, self.cel).map_err(|_unresolved| ScopeRefused::Unresolved)
    }

    /// What either rule needs of the call and of the party asking about it.
    fn read(
        &self,
        party: &Caller,
        call_id: CallId,
        record: &CallRecord,
    ) -> Result<Reading, NotAuthorized> {
        let op: OpId = record
            .init
            .op_id
            .parse()
            .map_err(|error| NotAuthorized::OpNotAnOpId {
                call_id,
                named: record.init.op_id.clone(),
                error,
            })?;
        let revision = self
            .latest
            .contract(op.package())
            .ok_or(NotAuthorized::NoPolicy { call_id })?;
        let scope = resolve_scope(
            Reading::policy_of(&revision, &op).ok_or(NotAuthorized::NoPolicy { call_id })?,
            party,
            &op,
            self.cel,
        )
        .map_err(|_unresolved| NotAuthorized::ScopeUnresolved { call_id })?;
        Ok(Reading {
            asking: CallerIdentity {
                client: party.client.clone(),
                user: party.user.clone(),
                tenant: party.tenant.clone(),
                scope,
            },
            op,
            revision,
        })
    }
}

/// What a node reads before it applies either rule: the call's op, the revision this node holds it in, and the
/// party with the dedup scope that op computes for it.
struct Reading {
    asking: CallerIdentity,
    op: OpId,
    revision: Arc<LoadedRevision>,
}

impl Reading {
    /// The call as both rules read it: the id the Backend answered for, and the op already parsed, so no rule
    /// reads an unparsed record.
    fn call_identity(&self, call_id: CallId, record: &CallRecord) -> CallIdentity {
        CallIdentity {
            id: call_id,
            op: self.op.clone(),
            tenant: record.init.tenant.clone(),
            scope: record.init.scope.clone(),
            client_id: record.init.client_id.clone(),
            user_issuer: record.init.user_issuer.clone(),
            user_subject: record.init.user_subject.clone(),
        }
    }

    /// The op's effective policy as this node holds it; `None` for an op the node lost or whose options its
    /// current configuration makes INVALID, which leaves the node no rule to apply.
    fn policy(&self, call_id: CallId) -> Result<&EffectiveOpPolicy, NotAuthorized> {
        Self::policy_of(&self.revision, &self.op).ok_or(NotAuthorized::NoPolicy { call_id })
    }

    fn policy_of<'r>(revision: &'r LoadedRevision, op: &OpId) -> Option<&'r EffectiveOpPolicy> {
        revision.op(op).and_then(LoadedOp::policy)
    }
}

/// Logs which refusal a party really met, so an operator can tell a party the rules refused from one that
/// named a call that does not exist — the answer the two get is the same.
pub fn log_refusal(not_authorized: &NotAuthorized) {
    tracing::debug!(reason = %not_authorized, "a party may not have the call it named");
}

fn decided(call_id: CallId, decision: AuthzDecision) -> Result<(), NotAuthorized> {
    match decision {
        AuthzDecision::Allow => Ok(()),
        AuthzDecision::Deny(denial) => Err(NotAuthorized::Denied { call_id, denial }),
    }
}

#[cfg(test)]
#[path = "call_authz_test.rs"]
mod call_authz_test;
