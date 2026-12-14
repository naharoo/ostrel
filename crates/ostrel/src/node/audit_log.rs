//! The audit log a node writes through.

use std::sync::Arc;

use ostrel_backend::Backend;
use ostrel_config::ClusterConfig;
use ostrel_core::audit::{AuditClock, AuditLog};
use ostrel_core::node_clock::NodeClock;

/// The audit log of a node: its records go to the log, and to the Backend when `audit.store_in_backend` says.
pub(super) fn audit_log(
    config: &ClusterConfig,
    backend: &'static dyn Backend,
    clock: &'static NodeClock,
) -> AuditLog {
    let now: AuditClock = Arc::new(move || clock.backend_now().ok());
    if config.audit.store_in_backend {
        AuditLog::stored_in(backend, now)
    } else {
        AuditLog::log_only(now)
    }
}

#[cfg(test)]
#[path = "audit_log_test.rs"]
mod audit_log_test;
