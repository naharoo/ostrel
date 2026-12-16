//! The audit log a node writes through.

use std::sync::Arc;

use ostrel_backend::Backend;
use ostrel_config::ClusterConfig;
use ostrel_core::audit::{AuditClock, AuditLog};
use ostrel_core::node_clock::NodeClock;

/// How many reads of a call's trace the log has going at once; a record that finds them all taken is made without one.
const TRACE_READS_AT_ONCE: usize = 256;

/// The audit log of a node: its records go to the log, and to the Backend when `audit.store_in_backend` says.
pub(super) fn audit_log(
    config: &ClusterConfig,
    backend: &'static dyn Backend,
    clock: &'static NodeClock,
) -> AuditLog {
    let now: AuditClock = Arc::new(move || clock.backend_now().ok());
    let log = if config.audit.store_in_backend {
        AuditLog::stored_in(backend, now)
    } else {
        AuditLog::log_only(now)
    };
    log.reading_calls_from(backend, TRACE_READS_AT_ONCE)
}

#[cfg(test)]
#[path = "audit_log_test.rs"]
mod audit_log_test;
