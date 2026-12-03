use std::fmt;
use std::pin::Pin;

use futures_core::Stream;
use ostrel_proto::identifiers::{AttemptRef, CallId, GroupName, NodeId, OpId};

use super::calls::CallState;
use super::contracts::Seq;
use super::streams::StreamRef;

/// A notification channel: where the Backend publishes hints about state changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Channel {
    Contracts,
    Membership,
    Queue { op: OpId, group: QueueGroup },
    Call(CallId),
    Node(NodeId),
}

impl Channel {
    /// The stable name adapters publish and subscribe under: `contracts`, `membership`, `queue:{op}:{group}`
    /// (`*` for the unassigned queue), `call:{call_id}` and `node:{node_id}`. Neither `OpId`s, group names nor
    /// identifiers contain `:`, so names never collide.
    pub fn name(&self) -> String {
        match self {
            Self::Contracts => "contracts".to_owned(),
            Self::Membership => "membership".to_owned(),
            Self::Queue { op, group } => format!("queue:{op}:{group}"),
            Self::Call(call_id) => format!("call:{call_id}"),
            Self::Node(node_id) => format!("node:{node_id}"),
        }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

/// The queue of an op that an invocation waits in: one group's queue, or the unassigned queue any allowed
/// group's registrations may claim from. Its text form is the group name, or `*` for the unassigned queue.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QueueGroup {
    Group(GroupName),
    Unassigned,
}

impl fmt::Display for QueueGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Group(group) => group.fmt(f),
            Self::Unassigned => f.write_str("*"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    ContractsChanged {
        seq: Seq,
    },
    MembershipChanged {
        op: OpId,
    },
    Enqueued {
        op: OpId,
        group: QueueGroup,
    },
    /// The call ended, reported progress, got a branch result, had stream activity or was cancelled.
    CallChanged {
        call_id: CallId,
        state: CallState,
    },
    /// Published to the node holding the attempt's Session.
    CancelAttempt {
        attempt: AttemptRef,
        reason: String,
    },
    StreamActivity {
        stream: StreamRef,
    },
}

/// The notifications of a subscription. Lossy: consumers converge by polling as well.
pub type EventStream = Pin<Box<dyn Stream<Item = Event> + Send>>;

#[cfg(test)]
#[path = "notifications_test.rs"]
mod notifications_test;
