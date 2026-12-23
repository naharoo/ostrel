use std::fmt;
use std::pin::Pin;

use futures_core::Stream;
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, GroupName, OpId};
use ostrel_values::NodeId;

use super::calls::CallState;
use super::contracts::Seq;
use super::streams::StreamRef;

/// How many undelivered notifications a subscription holds before it drops the oldest. Notifications are hints,
/// so a subscriber that falls behind loses some and converges by polling.
pub const INBOX_CAPACITY: usize = 1024;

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

    /// Whether `event` is published on this channel. A node channel carries the cancels of any attempt, as only
    /// the attempt's record knows which node holds it.
    pub fn carries(&self, event: &Event) -> bool {
        match (self, event) {
            (Self::Contracts, Event::ContractsChanged { .. })
            | (Self::Membership, Event::MembershipChanged { .. })
            | (Self::Node(_), Event::CancelAttempt { .. }) => true,
            (
                Self::Queue { op, group },
                Event::Enqueued {
                    op: of,
                    group: into,
                },
            ) => op == of && group == into,
            (Self::Call(call_id), Event::CallChanged { call_id: of, .. }) => call_id == of,
            (Self::Call(call_id), Event::StreamActivity { stream }) => *call_id == stream.call_id,
            (
                Self::Contracts
                | Self::Membership
                | Self::Queue { .. }
                | Self::Call(_)
                | Self::Node(_),
                Event::ContractsChanged { .. }
                | Event::MembershipChanged { .. }
                | Event::Enqueued { .. }
                | Event::CallChanged { .. }
                | Event::CancelAttempt { .. }
                | Event::StreamActivity { .. }
                | Event::Delivery(_),
            ) => false,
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
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
    /// What the subscription says of its own delivery. Nothing publishes it and no channel carries it: an adapter
    /// puts it in the subscriptions whose delivery lapsed, and, as [`Delivery::Resumed`], in one whose inbox
    /// dropped events. An adapter whose delivery cannot lapse and whose inboxes never drop puts none.
    Delivery(Delivery),
}

/// What a subscription tells its holder about whether notifications reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Delivery stopped: notifications published from now on may not arrive until [`Self::Resumed`].
    Interrupted,
    /// Delivery is back, or notifications were dropped from the subscription's inbox: some published since
    /// [`Self::Interrupted`], or since the last notice, may be missing, so the holder reads what it waits on
    /// again.
    Resumed,
}

/// The notifications of a subscription. Lossy: consumers converge by polling as well.
pub type EventStream = Pin<Box<dyn Stream<Item = Event> + Send>>;

#[cfg(test)]
#[path = "notifications_test.rs"]
mod notifications_test;
