use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
use ostrel_values::{NodeId, Ts};

use super::opaque_id::SessionId;

/// A responder's declaration that its Session serves `ops` in `group` with `capacity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub reg_id: RegId,
    /// The client that owns the registration; only it may re-bind it. Never empty.
    pub client_id: String,
    pub session_id: SessionId,
    pub node_id: NodeId,
    pub group: GroupName,
    /// All ops of one contract.
    pub ops: Vec<OpId>,
    pub capacity: u32,
    /// Instance labels.
    pub labels: BTreeMap<String, String>,
    pub lease_ttl: Duration,
    /// The SDK the responder's Session declared, as `<name>/<version>`; none when the Session named none.
    pub sdk: Option<String>,
}

/// What a `deregister` did to the registration it named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deregistration {
    /// The registration was live and is gone.
    Removed,
    /// There was no live registration of that id: it never existed, was removed already, or its lease had ended
    /// (a lapsed registration that was still stored is deleted all the same).
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegRenewal {
    pub reg_id: RegId,
    pub advertised_credits: u32,
}

/// The lease of one renewed registration, in the order of the renewals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseState {
    Ok { expires_at: Ts },
    Gone,
}

/// One group of an op's live membership.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    pub group: GroupName,
    pub live_registrations: u32,
    /// The sum of the last credits its live registrations advertised; approximate by design.
    pub advertised_credits: u64,
    /// How many attempts of the op run in the group now (those a `group_max_in_flight` counts); approximate by
    /// design, as the claim is the exact check. An adapter counts it from what it keeps per group, never by a round
    /// trip per attempt (the in-process adapter reads its own calls): every dispatch reads it. It may count an attempt whose call has ended until the attempt's
    /// lease passes, and never counts fewer than the group has: counting one too many only costs a skipped group.
    pub running_attempts: u64,
    /// How many of `live_registrations` belong to the node that asked: a two-way split of the totals, not a
    /// breakdown by node, because an asker only needs to know whether it has capacity of its own.
    pub local_registrations: u32,
    /// The part of `advertised_credits` the asking node's live registrations advertised; approximate by design.
    pub local_credits: u64,
}

/// Narrows a registrations listing; an absent field matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegFilter {
    pub op: Option<OpId>,
    pub group: Option<GroupName>,
    pub node: Option<NodeId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationInfo {
    pub registration: Registration,
    pub advertised_credits: u32,
    pub expires_at: Ts,
}
