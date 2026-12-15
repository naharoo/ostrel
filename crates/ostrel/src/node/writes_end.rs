//! How the drain ends the writes of the control port and the audit log they feed.

use std::future::Future;

use ostrel_core::audit::AuditLog;
use tokio::time::{Instant, sleep_until};

/// Waits for the writes of the control port, `idle` completing when none runs, and then for the audit log to
/// append what it holds, both by `ends_by`.
pub(super) async fn finish_writes(idle: impl Future<Output = ()>, audit: &AuditLog, ends_by: Instant) {
    tokio::select! {
        () = idle => {}
        () = sleep_until(ends_by) => {
            tracing::warn!("a write of the control port was still running when the node stopped, and its audit record may be lost");
        }
    }
    audit.finish(sleep_until(ends_by)).await;
}

#[cfg(test)]
#[path = "writes_end_test.rs"]
mod writes_end_test;
