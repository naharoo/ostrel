//! How the drain ends the writes of the control port and the audit log they feed.

use std::future::Future;

use ostrel_core::audit::AuditLog;
use tokio::time::{Instant, sleep_until};

/// Waits for the writes of the control port, `idle` completing when none runs, for at most half of the time that
/// is left before `ends_by`: a write the Backend never answers cannot take the time the spans and the audit
/// records of the writes before it need.
pub(super) async fn writes_ended(idle: impl Future<Output = ()>, ends_by: Instant) {
    let now = Instant::now();
    let writes_end = now + ends_by.saturating_duration_since(now) / 2;
    tokio::select! {
        () = idle => {}
        () = sleep_until(writes_end) => {
            tracing::warn!("a write of the control port was still running when the node stopped, and its audit record may be lost");
        }
    }
}

/// Gives the audit log until `ends_by` to append what it holds.
pub(super) async fn finish_audit(audit: &AuditLog, ends_by: Instant) {
    audit.finish(sleep_until(ends_by)).await;
}

#[cfg(test)]
#[path = "writes_end_test.rs"]
mod writes_end_test;
