//! The control port of a node: the Admin API's contract endpoints.

use std::sync::Arc;
use std::time::SystemTime;

use axum::Router;
use ostrel_auth::control::ControlAuth;
use ostrel_backend::Backend;
use ostrel_control::admin_api::{AdminApiState, ContractCheck, ContractPush, router};
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::pipeline::ContractPipeline;

/// The parts of a node the Admin API's contract endpoints read, which live as long as the process.
#[derive(Clone, Copy)]
pub struct ContractParts {
    pub pipeline: &'static ContractPipeline,
    pub backend: &'static dyn Backend,
    pub latest: &'static LatestRevisions,
}

/// The Admin API's routes, bound to the node's contract pipeline.
pub fn admin_api(
    parts: ContractParts,
    auth: Arc<ControlAuth>,
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
) -> Router {
    let ContractParts {
        pipeline,
        backend,
        latest,
    } = parts;
    router(AdminApiState {
        auth,
        check: ContractCheck::new(move |principal, request| {
            Box::pin(async move { pipeline.check(backend, latest, &principal, &request).await })
        }),
        push: ContractPush::new(move |principal, request| {
            Box::pin(async move { pipeline.push(backend, latest, &principal, &request).await })
        }),
        now,
    })
}
