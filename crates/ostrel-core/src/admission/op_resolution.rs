//! The op a call names: its latest revision, its policy and its request schema.

use std::sync::Arc;

use ostrel_config::{DEFAULT_EXPOSE_LABEL, ListenerConfig};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::contract_descriptor::exchange_pattern;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp, LoadedRevision, OpValidity};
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
    ensure_visible_on(op, listener)?;
    let request_schema = match op.validity() {
        OpValidity::Valid(valid) => valid.request_schema().clone(),
        OpValidity::Invalid(_) => return Err(Rejection::OpInvalid),
    };
    let policy = op.policy().ok_or(Rejection::OpInvalid)?.clone();
    let exchange_pattern = exchange_pattern_of(&id, &revision)?;
    let deprecated = op.is_deprecated();
    Ok(ResolvedOp {
        id,
        revision,
        deprecated,
        exchange_pattern,
        policy,
        request_schema,
    })
}

/// Whether a party on `listener` may see the op at all: the listener serves a label the op exposes, and a
/// valid op does not expose that label only through ones no listener can serve. An INVALID op is visible
/// wherever one of its labels is served, so that what it still holds stays reachable. This is the one rule that
/// hides an op from a listener; every path that names an op or one of its calls applies it.
pub fn ensure_visible_on(op: &LoadedOp, listener: &ListenerConfig) -> Result<(), Rejection> {
    let expose = match op.policy() {
        Some(policy) => policy.expose.value.clone(),
        None => vec![DEFAULT_EXPOSE_LABEL.to_owned()],
    };
    let mut served = expose
        .iter()
        .filter(|label| listener.expose.contains(label));
    let visible = match op.validity() {
        OpValidity::Valid(_) => served.any(|label| op.validity().is_servable_via(label)),
        OpValidity::Invalid(_) => served.next().is_some(),
    };
    if visible {
        Ok(())
    } else {
        Err(Rejection::OpNotExposed)
    }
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
