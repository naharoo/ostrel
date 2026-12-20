use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome};
use ostrel_values::Ts;

use super::calls::CallState;

/// Whether a transition made its change in this request, or an earlier request for the same thing had made it
/// already and this one found it done.
///
/// A node that sends a request again after losing its answer gets [`Made::Replay`] when the first send took
/// effect; counting only what was made [`Made::New`] counts every transition once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    New,
    Replay,
}

/// What a transition changed in a call and its attempts. A replay moved nothing, so every state it names is the
/// state its call and attempts are in.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    pub made: Made,
    pub call: CallMove,
    /// The attempts the transition ended or began stopping; none when it touched no claimed attempt.
    pub attempts: Vec<AttemptMove>,
}

/// The state a call left and the state it entered, which are equal while the call keeps running with an
/// attempt stopping.
#[derive(Debug, Clone, PartialEq)]
pub struct CallMove {
    /// Whose call it was: its op, its exchange pattern and the Backend time it was admitted at, which a replay
    /// and a first answer name alike.
    pub op: OpId,
    pub exchange_pattern: ExchangePattern,
    pub admitted_at: Ts,
    pub left: CallState,
    pub entered: CallState,
    /// The call's final outcome, once it is terminal.
    pub outcome: Option<Outcome>,
    /// What the end of an attempt led to, which a Broadcast branch's call state does not show.
    pub led_to: LedTo,
    /// Whether the call's trace is sampled: the sampled flag of the trace flags its admission carried. A trace
    /// that carried none a node can read is not sampled.
    pub sampled: bool,
    /// The 32 hex digits of the call's trace id, present exactly when `sampled` is true.
    pub trace_id: Option<String>,
}

impl CallMove {
    /// Whether this move is what completed the call: it entered `Completed` from another state.
    pub fn completed_it(&self) -> bool {
        self.entered == CallState::Completed && self.left != CallState::Completed
    }
}

/// What the end of an attempt led to: a transition leads to at most one of them. A replay names what the first
/// answer named.
#[derive(Debug, Clone, PartialEq)]
pub enum LedTo {
    /// The transition scheduled no further attempt.
    Nothing,
    /// The attempt's branch backs off for another attempt, after the attempt that `outcome` is of: an attempt
    /// that ended, or one that stopped for it, or one no responder claimed. The retry is attempt `attempt` and
    /// is due at `at`.
    Retry {
        outcome: Outcome,
        attempt: AttemptNumber,
        at: Ts,
    },
    /// The attempt's invocation was queued again in `group`, the group the attempt was claimed in.
    Redelivery { group: GroupName },
}

/// The phase an attempt left and the phase it entered.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptMove {
    pub attempt: AttemptRef,
    /// The op of the attempt's call and the group the attempt was claimed in.
    pub op: OpId,
    pub group: GroupName,
    pub left: AttemptPhase,
    pub entered: AttemptPhase,
    /// The attempt's own outcome, once it ended.
    pub outcome: Option<Outcome>,
}

impl AttemptMove {
    /// Whether this move is what ended the attempt: it entered `Ended` from another phase.
    pub fn ended_it(&self) -> bool {
        self.entered == AttemptPhase::Ended && self.left != AttemptPhase::Ended
    }
}

/// Where a claimed attempt is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptPhase {
    Running,
    /// Live but asked to stop: it keeps its lease until it answers or is ended.
    Stopping,
    Ended,
}

#[cfg(test)]
#[path = "moved_test.rs"]
mod moved_test;
