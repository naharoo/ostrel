//! The control port of a node: the Admin API's contract endpoints.

use std::sync::Arc;
use std::time::SystemTime;

use axum::Router;
use ostrel_auth::control::ControlAuth;
use ostrel_backend::Backend;
use ostrel_control::admin_api::{AdminApiState, ContractCheck, ContractPush, router};
use ostrel_core::audit::AuditLog;
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::pipeline::ContractPipeline;

/// The parts of a node the Admin API's contract endpoints read, which live as long as the process.
#[derive(Clone, Copy)]
pub struct ContractParts {
    pub pipeline: &'static ContractPipeline,
    pub backend: &'static dyn Backend,
    pub latest: &'static LatestRevisions,
}

/// The contract check and push of this node, each reading the Backend through the node's pipeline.
pub fn contract_endpoints(parts: ContractParts) -> (ContractCheck, ContractPush) {
    let ContractParts {
        pipeline,
        backend,
        latest,
    } = parts;
    (
        ContractCheck::new(move |principal, request| {
            Box::pin(async move { pipeline.check(backend, latest, &principal, &request).await })
        }),
        ContractPush::new(move |principal, request| {
            Box::pin(async move { pipeline.push(backend, latest, &principal, &request).await })
        }),
    )
}

/// The Admin API's routes, bound to the node's contract pipeline.
pub fn admin_api(
    parts: ContractParts,
    auth: Arc<ControlAuth>,
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    audit: Arc<AuditLog>,
) -> Router {
    let (check, push) = contract_endpoints(parts);
    router(AdminApiState {
        auth,
        check,
        push,
        now,
        audit,
    })
}

#[cfg(test)]
#[path = "control_port_test.rs"]
mod control_port_test;
