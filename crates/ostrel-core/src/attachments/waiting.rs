//! What an attachment does with the call it just read.

use std::time::Duration;

use ostrel_proto::identifiers::Ts;
use ostrel_proto::ostrel::gateway::v1::{BranchResult, Outcome};

use super::attachment::Attachment;
use super::lookup::Found;

/// What an attachment does with the call it just read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    /// The call is terminal: the result it kept completes the answer.
    Completed(Outcome),
    /// Ostrel decided the call's outcome while its attempts stop; the attachment takes it, with the branches of
    /// a Broadcast as they stand, without waiting for them to end.
    Decided {
        outcome: Outcome,
        branches: Vec<BranchResult>,
    },
    /// The attachment ran out of its own time while the call ran on: it stops waiting and the call is not
    /// affected.
    GaveUp,
    /// Backend time has reached the call's deadline with no outcome decided yet.
    ReachDeadline,
    /// Nothing yet; the call is read again after the duration.
    Poll { after: Duration },
}

/// What the attachment does with `found` at `now`.
///
/// A party that notices the call deadline makes the transition itself instead of waiting for a reaper, which is
/// what makes the end of a call prompt for everyone; it does so before giving up on its own deadline, because
/// an outcome the Backend decided beats one this party would have to invent. A decided outcome beats both: the
/// first outcome decided for a call is the one every party gets.
pub(crate) fn step(
    found: &Found,
    attachment: &Attachment,
    now: Ts,
    poll_interval: Duration,
) -> Step {
    let progress = match found {
        Found::Completed { outcome, .. } => return Step::Completed(outcome.clone()),
        Found::InProgress { progress, .. } => progress,
    };
    if let Some(decided) = &progress.pending_outcome {
        return Step::Decided {
            outcome: decided.clone(),
            branches: progress.pending_branches.clone(),
        };
    }
    if now >= progress.deadline {
        return Step::ReachDeadline;
    }
    match attachment.remaining(now) {
        None => Step::GaveUp,
        Some(left) => Step::Poll {
            after: left.min(poll_interval),
        },
    }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
