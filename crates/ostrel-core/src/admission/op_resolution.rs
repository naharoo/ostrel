//! The op a call names: its latest revision, its policy and its request schema.

use std::sync::Arc;

use ostrel_config::{DEFAULT_EXPOSE_LABEL, ListenerConfig};
use ostrel_proto::identifiers::OpId;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::contract_descriptor::exchange_pattern;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedRevision, OpValidity};
use ostrel_registry::op_policy::EffectiveOpPolicy;
use ostrel_registry::schema_validation::PayloadSchema;
use ostrel_registry::servability::listener_supports;

use crate::admission::rejection::Rejection;

/// The op a call names, as the node holds it.
pub struct ResolvedOp {
    pub id: OpId,
    pub revision: Arc<LoadedRevision>,
    pub deprecated: bool,
    pub exchange_pattern: ExchangePattern,
    pub policy: EffectiveOpPolicy,
    pub request_schema: PayloadSchema,
}

/// The op `op_text` names in its latest revision, if the Listener may serve it.
pub fn resolve_op(
    latest: &LatestRevisions,
    op_text: &str,
    listener: &ListenerConfig,
) -> Result<ResolvedOp, Rejection> {
    let id = op_text
        .parse::<OpId>()
        .map_err(|_invalid| Rejection::UnknownOp)?;
    let revision = latest.contract(id.package()).ok_or(Rejection::UnknownOp)?;
    let op = revision.op(&id).ok_or(Rejection::UnknownOp)?;
    let expose = match op.policy() {
        Some(policy) => policy.expose.value.clone(),
        None => vec![DEFAULT_EXPOSE_LABEL.to_owned()],
    };
    let served = expose
        .iter()
        .filter(|label| listener.expose.contains(label))
        .collect::<Vec<_>>();
    if served.is_empty() {
        return Err(Rejection::OpNotExposed);
    }
    if !op.validity().is_valid() {
        return Err(Rejection::OpInvalid);
    }
    let policy = op.policy().ok_or(Rejection::OpInvalid)?.clone();
    if !served
        .iter()
        .any(|label| op.validity().is_servable_via(label))
    {
        return Err(Rejection::OpNotExposed);
    }
    let OpValidity::Valid(valid) = op.validity() else {
        return Err(Rejection::OpInvalid);
    };
    let exchange_pattern = exchange_pattern_of(&id, &revision)?;
    let deprecated = op.is_deprecated();
    let request_schema = valid.request_schema().clone();
    Ok(ResolvedOp {
        id,
        revision,
        deprecated,
        exchange_pattern,
        policy,
        request_schema,
    })
}

/// Whether the Listener can carry the op's exchange pattern with the op's dispatch.
pub fn check_listener_support(op: &ResolvedOp, listener: &ListenerConfig) -> Result<(), Rejection> {
    let dispatch = op.policy.dispatch.value;
    if listener_supports(listener.kind, op.exchange_pattern, dispatch) {
        return Ok(());
    }
    Err(Rejection::ListenerUnsupported {
        exchange_pattern: op.exchange_pattern,
        dispatch,
    })
}

/// The exchange pattern of the op's rpc.
fn exchange_pattern_of(id: &OpId, revision: &LoadedRevision) -> Result<ExchangePattern, Rejection> {
    let service_name = format!("{}.{}", id.package(), id.service());
    let service = revision
        .pool()
        .get_service_by_name(&service_name)
        .ok_or(Rejection::UnknownOp)?;
    let method = service
        .methods()
        .find(|method| method.name() == id.method())
        .ok_or(Rejection::UnknownOp)?;
    Ok(exchange_pattern(&method))
}

#[cfg(test)]
#[path = "op_resolution_test.rs"]
mod op_resolution_test;
