//! The notification channels one node holds, and the Backends on which holding one is worth anything.

use ostrel_backend::types::{Capabilities, Channel, QueueGroup};
use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};
use ostrel_values::NodeId;

/// The channels one node subscribes to. A notification is a hint that makes a node prompt; every component
/// that waits also polls, so a node whose Backend publishes nothing subscribes to nothing and converges
/// through its polling fallbacks alone.
pub struct Subscriptions {
    notified: bool,
    node_id: NodeId,
}

impl Subscriptions {
    pub fn of_node(capabilities: &Capabilities, node_id: NodeId) -> Self {
        Self {
            notified: capabilities.notifications,
            node_id,
        }
    }

    /// The channels the node holds for as long as it runs: the contract changes it reloads on, the membership
    /// changes its group selection reads, and the cancels of the attempts its own Sessions hold.
    pub fn always(&self) -> Vec<Channel> {
        self.held([
            Channel::Contracts,
            Channel::Membership,
            Channel::Node(self.node_id),
        ])
    }

    /// The channel that wakes the node before the next read of a call a party on it waits on; let go once that
    /// party has its answer.
    pub fn of_call(&self, call_id: CallId) -> Vec<Channel> {
        self.held([Channel::Call(call_id)])
    }

    /// The channels of one op a local Session registered for: its group's queue, and the op's unassigned
    /// queue, whose invocations that group's registrations may claim as well.
    pub fn of_registration(&self, op: &OpId, group: &GroupName) -> Vec<Channel> {
        self.held([
            Channel::Queue {
                op: op.clone(),
                group: QueueGroup::Group(group.clone()),
            },
            Channel::Queue {
                op: op.clone(),
                group: QueueGroup::Unassigned,
            },
        ])
    }

    fn held<const N: usize>(&self, channels: [Channel; N]) -> Vec<Channel> {
        if self.notified {
            channels.into()
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
#[path = "subscriptions_test.rs"]
mod subscriptions_test;
