//! What an attachment does with the call it just read.

use std::time::Duration;

use ostrel_backend::types::CallState;
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Outcome, OutcomeCode};
use ostrel_values::Ts;

use crate::attempt_end::is_the_call_deadlines;

use super::attachment::Attachment;
use super::lookup::{Found, InProgress};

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
    GaveUp { attempts: u32 },
    /// Backend time has reached the call's deadline with no outcome decided yet.
    ReachDeadline,
    /// Nothing yet; the call is read again after the duration.
    Poll { after: Duration },
}

/// The longest the poll of a party whose notifications reach it is stretched to by idle reads, which doubles it
/// from the poll interval each read that found nothing.
pub(crate) const IDLE_POLL_CAP: Duration = Duration::from_secs(30);

/// How long a party that has read an idle call `idle_reads` times in a row waits for the next read: the poll
/// interval doubled that many times up to [`IDLE_POLL_CAP`], and never beyond the call's deadline, which no
/// notification announces. A poll interval beyond the cap is not shortened.
fn idle_poll(poll_interval: Duration, idle_reads: u32, call_deadline: Ts, now: Ts) -> Duration {
    let until_deadline = call_deadline
        .unix_micros()
        .checked_sub(now.unix_micros())
        .and_then(|micros| u64::try_from(micros).ok())
        .map_or(Duration::ZERO, Duration::from_micros);
    let doubled = poll_interval.saturating_mul(2_u32.saturating_pow(idle_reads));
    doubled
        .min(IDLE_POLL_CAP)
        .min(until_deadline)
        .max(poll_interval)
}

/// What the attachment does with `found` at `now`.
///
/// A party that notices the call deadline makes the transition itself instead of waiting for a reaper, which is
/// what makes the end of a call prompt for everyone; it does so before giving up on its own deadline, because
/// an outcome the Backend decided beats one this party would have to invent. What a pending outcome answers is
/// one rule for every party: the outcome of a cancel, and whatever is pending once a cancel stands, answers
/// everyone at once; the outcome of the call deadline answers at once the parties whose own deadline is not
/// after it; any other pending outcome, a timer's or the end of another attempt, may still be outrun by the
/// stopping attempt's own result, so its parties wait until the call deadline, when the parties whose own
/// deadline is not after it are answered `DEADLINE_EXCEEDED`. A party whose deadline is after the call's waits
/// for the call's final outcome within its own time.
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
    match &progress.pending_outcome {
        Some(pending) => {
            if let Some(answer) = answer_to_pending(pending, progress, attachment, now) {
                return answer;
            }
        }
        None if now >= progress.deadline => return Step::ReachDeadline,
        None => {}
    }
    match attachment.remaining(now) {
        None => Step::GaveUp {
            attempts: progress.attempts,
        },
        Some(left) => Step::Poll {
            after: left.min(idle_poll(
                poll_interval,
                attachment.idle_reads(),
                progress.deadline,
                now,
            )),
        },
    }
}

/// What `pending` answers the attachment now, if anything.
fn answer_to_pending(
    pending: &Outcome,
    progress: &InProgress,
    attachment: &Attachment,
    now: Ts,
) -> Option<Step> {
    let decided = || Step::Decided {
        outcome: pending.clone(),
        branches: progress.pending_branches.clone(),
    };
    if progress.state == CallState::Completed
        || progress.cancel_requested
        || pending.code == i32::from(OutcomeCode::Cancelled)
    {
        return Some(decided());
    }
    let own_time_ends_with_the_call = attachment.deadline() <= progress.deadline;
    if is_the_call_deadlines(pending) {
        return own_time_ends_with_the_call.then(decided);
    }
    (own_time_ends_with_the_call && now >= progress.deadline).then_some(Step::GaveUp {
        attempts: progress.attempts,
    })
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
