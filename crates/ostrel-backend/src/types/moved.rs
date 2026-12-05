use ostrel_proto::identifiers::AttemptRef;
use ostrel_proto::ostrel::gateway::v1::Outcome;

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
    pub left: CallState,
    pub entered: CallState,
    /// The call's final outcome, once it is terminal.
    pub outcome: Option<Outcome>,
}

/// The phase an attempt left and the phase it entered.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptMove {
    pub attempt: AttemptRef,
    pub left: AttemptPhase,
    pub entered: AttemptPhase,
    /// The attempt's own outcome, once it ended.
    pub outcome: Option<Outcome>,
}

/// Where a claimed attempt is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptPhase {
    Running,
    /// Live but asked to stop: it keeps its lease until it answers or is ended.
    Stopping,
    Ended,
}
