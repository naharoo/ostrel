//! What follows an attempt that ended with an outcome: the retry its policy asks for, or the end of its call.

use ostrel_backend::types::{CallRecord, Next};
use ostrel_proto::identifiers::{AttemptNumber, Ts};
use ostrel_proto::ostrel::gateway::v1::Outcome;

/// The continuation of the attempt `attempt` of the call, which ended with `outcome` at `now`.
pub fn next_after(record: &CallRecord, attempt: AttemptNumber, outcome: &Outcome, now: Ts) -> Next {
    let _ = (record, attempt, outcome, now);
    Next::Final
}

#[cfg(test)]
#[path = "attempt_end_test.rs"]
mod attempt_end_test;
