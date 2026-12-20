//! Whether an attempt this node claimed still runs, as the Backend sees it.

use ostrel_backend::Backend;
use ostrel_backend::types::CallRecord;
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_values::Ts;

/// Whether the Backend still lets `attempt` run: it has not ended and its lease has not run out at the Backend's
/// own time. Once either has happened the Backend may hand the call to another attempt, so an invocation of this
/// one must not be delivered. An answer the Backend cannot give counts as no: the attempt then ends with its
/// lease and the call goes on.
pub(super) async fn attempt_is_live(backend: &dyn Backend, attempt: &AttemptRef) -> bool {
    let record = match backend.call(&attempt.call_id).await {
        Ok(Some(record)) => record,
        Ok(None) => return false,
        Err(error) => {
            tracing::warn!(%error, call_id = %attempt.call_id, "the attempt of a claimed invocation cannot be confirmed live");
            return false;
        }
    };
    match backend.now().await {
        Ok(now) => runs_at(&record, attempt, now),
        Err(error) => {
            tracing::warn!(%error, call_id = %attempt.call_id, "the attempt of a claimed invocation cannot be confirmed live");
            false
        }
    }
}

fn runs_at(record: &CallRecord, attempt: &AttemptRef, now: Ts) -> bool {
    record
        .branches
        .iter()
        .find(|branch| branch.branch == attempt.branch)
        .and_then(|branch| {
            branch
                .attempts
                .iter()
                .find(|claimed| claimed.attempt == attempt.attempt)
        })
        .is_some_and(|claimed| claimed.ended_at.is_none() && now < claimed.lease_expires_at)
}

#[cfg(test)]
#[path = "attempt_live_test.rs"]
mod attempt_live_test;
