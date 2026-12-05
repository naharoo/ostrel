//! What follows an attempt that ended with an outcome: the retry its policy asks for, or the end of its call.

use std::time::Duration;

use ostrel_backend::types::{CallRecord, Next};
use ostrel_proto::identifiers::{AttemptNumber, Branch, Ts};
use ostrel_proto::ostrel::Delivery;
use ostrel_proto::ostrel::gateway::v1::Outcome;

use crate::retry_decision::{BackoffDraw, RetryQuery, RetryRule, retry_at};

/// Whether the call's policy snapshot allows a second attempt, so that reading Backend time to decide a retry
/// can be left out of the end of every other call.
pub fn allows_retries(record: &CallRecord) -> bool {
    record
        .init
        .policy
        .as_ref()
        .and_then(|snapshot| snapshot.retry.as_ref())
        .is_some_and(|retry| retry.max_attempts > 1)
}

/// The continuation of the attempt `attempt` of the call, which ended with `outcome` at `now`: a retry when the
/// policy snapshot asks for one, else the end of the attempt.
///
/// Only the current attempt of a call that has no pending outcome and no cancel is retried; any other attempt
/// ends only itself, and a call whose snapshot holds no usable retry rule never retries.
pub fn next_after(record: &CallRecord, attempt: AttemptNumber, outcome: &Outcome, now: Ts) -> Next {
    let Some(snapshot) = &record.init.policy else {
        return Next::Final;
    };
    let Some(Ok(rule)) = snapshot.retry.as_ref().map(RetryRule::of_snapshot) else {
        return Next::Final;
    };
    let Ok(delivery) = Delivery::try_from(snapshot.delivery) else {
        return Next::Final;
    };
    let Some(branch) = record
        .branches
        .iter()
        .find(|branch| branch.branch == Branch::Unicast)
    else {
        return Next::Final;
    };
    if branch.current_attempt != attempt
        || branch.pending_outcome.is_some()
        || record.cancel.is_some()
    {
        return Next::Final;
    }
    let query = RetryQuery {
        rule: &rule,
        delivery,
        outcome,
        retries: branch.retries,
        now,
        deadline: record.deadline,
        timeout: Duration::from_millis(snapshot.timeout_ms),
        attempt_timeout: snapshot.attempt_timeout_ms.map(Duration::from_millis),
    };
    retry_at(&query, &BackoffDraw::UNIFORM).map_or(Next::Final, Next::RetryAt)
}

#[cfg(test)]
#[path = "attempt_end_test.rs"]
mod attempt_end_test;
