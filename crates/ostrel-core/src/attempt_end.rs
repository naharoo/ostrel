//! What follows an attempt that ended with an outcome: the retry its policy asks for, or the end of its call.

use std::time::Duration;

use ostrel_backend::types::{CallRecord, Next};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch};
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_values::Ts;

use crate::retry_decision::{
    ATTEMPT_TIMEOUT, BackoffDraw, PROGRESS_TIMEOUT, RetryQuery, RetryRule, retry_at,
};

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

/// The continuation of the attempt `attempt` of the branch `branch` of the call, which ended with `outcome` at `now`: a retry when the
/// policy snapshot asks for one, else the end of the attempt.
///
/// An attempt that outlived its timeout (`outcome` is `DEADLINE_EXCEEDED` with the detail code
/// `ATTEMPT_TIMEOUT`) or reported no progress within its interval (`RESPONDER_FAILED` with the detail code
/// `PROGRESS_TIMEOUT`) is not over: its handler may still be running, so it is told to stop and stays live, with
/// the retry scheduled beside it or, where there is none, that outcome as the one its call waits with.
///
/// Only the current attempt of a branch that has no pending outcome, in a call with no cancel, is retried; any other attempt
/// ends only itself, and a call whose snapshot holds no usable retry rule never retries. `draw` decides the
/// jitter of the backoff a retry waits.
pub fn next_after(
    record: &CallRecord,
    branch: &Branch,
    attempt: AttemptNumber,
    outcome: &Outcome,
    now: Ts,
    draw: &BackoffDraw<'_>,
) -> Next {
    let retry_at = retry_time(record, branch, attempt, outcome, now, draw);
    match (is_stopped_by_a_timer(outcome), retry_at) {
        (false, Some(at)) => Next::RetryAt(at),
        (false, None) => Next::Final,
        (true, Some(at)) => Next::StopAndRetryAt(at),
        (true, None) => Next::Stop {
            pending_outcome: outcome.clone(),
        },
    }
}

/// Whether `outcome` is what a timer of the attempt decided when it stopped it, which its handler may still
/// outrun with a result.
pub(crate) fn is_stopped_by_a_timer(outcome: &Outcome) -> bool {
    let timer = [
        (OutcomeCode::DeadlineExceeded, ATTEMPT_TIMEOUT),
        (OutcomeCode::ResponderFailed, PROGRESS_TIMEOUT),
    ];
    timer.iter().any(|(code, detail_code)| {
        outcome.code == i32::from(*code) && outcome.detail_code == *detail_code
    })
}

/// Whether `outcome` is the one the call deadline decided for a unicast call, which a party whose own deadline
/// is not after the call's is answered at once while the call's attempt stops.
pub(crate) fn is_the_call_deadlines(outcome: &Outcome) -> bool {
    outcome.code == i32::from(OutcomeCode::DeadlineExceeded) && outcome.detail_code.is_empty()
}

fn retry_time(
    record: &CallRecord,
    wanted: &Branch,
    attempt: AttemptNumber,
    outcome: &Outcome,
    now: Ts,
    draw: &BackoffDraw<'_>,
) -> Option<Ts> {
    let snapshot = record.init.policy.as_ref()?;
    let rule = RetryRule::of_snapshot(snapshot.retry.as_ref()?).ok()?;
    let delivery = Delivery::try_from(snapshot.delivery).ok()?;
    let branch = record
        .branches
        .iter()
        .find(|branch| branch.branch == *wanted)?;
    if branch.current_attempt != attempt
        || branch.pending_outcome.is_some()
        || record.cancel.is_some()
    {
        return None;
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
    retry_at(&query, draw)
}

#[cfg(test)]
#[path = "attempt_end_test.rs"]
mod attempt_end_test;
