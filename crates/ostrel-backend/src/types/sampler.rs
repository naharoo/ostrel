use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_values::NodeId;

use super::notifications::QueueGroup;

/// The answer to a request for the sampler lease: the one lease of the cluster that makes a node the only one to
/// sample the cluster-wide gauges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplerLease {
    /// The requesting node holds the lease, newly taken or renewed.
    Held,
    /// A live lease belongs to another node.
    HeldBy(NodeId),
}

/// The four facts of the cluster that no node knows alone, read in one step from the Backend.
///
/// A key is present only for something that exists: an op with no call in flight, a queue that holds no
/// invocation and a group with no live registration of an op have no entry, so an entry is never zero except a
/// group's `free_credits`, which is zero when its live registrations advertise none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterCounts {
    /// The calls that were admitted and are not terminal, by op; a Broadcast is one call.
    pub calls_in_flight: BTreeMap<OpId, u64>,
    /// The invocations dispatched and not yet claimed, by the op and the queue that holds them, the unassigned
    /// queue included. An invocation whose queue expiry has come counts until the transition that removes it.
    pub queue_depth: BTreeMap<(OpId, QueueGroup), u64>,
    /// The live registrations that serve the op, by op and group; a registration of several ops counts for each.
    pub registrations: BTreeMap<(OpId, GroupName), u64>,
    /// The sum of the credits the live registrations that serve the op last advertised, by op and group.
    pub free_credits: BTreeMap<(OpId, GroupName), u64>,
}
