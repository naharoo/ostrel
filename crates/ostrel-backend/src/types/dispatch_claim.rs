use std::time::Duration;

use ostrel_gateway_proto::identifiers::RegId;
use ostrel_values::NodeId;

use super::calls::{ClaimRequest, Invocation, Transition};
use super::moved::Moved;
use super::opaque_id::{ClaimId, SessionId};

/// The claim `dispatch_and_claim` makes for the call it dispatches: who claims it and for how long its attempt
/// is leased. It claims that one call, never a batch, and has no continuation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalClaim {
    pub claim_id: ClaimId,
    pub reg_id: RegId,
    pub session_id: SessionId,
    pub node_id: NodeId,
    pub lease_ttl: Duration,
}

impl LocalClaim {
    /// The claim as the Backend remembers it by its claim id: a claim of one invocation.
    pub fn as_request(&self) -> ClaimRequest {
        ClaimRequest {
            claim_id: self.claim_id.clone(),
            reg_id: self.reg_id,
            session_id: self.session_id.clone(),
            node_id: self.node_id,
            max: 1,
            lease_ttl: self.lease_ttl,
            continuation: None,
        }
    }
}

/// Why `dispatch_and_claim` only dispatched the call, in the order the Backend decides them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotClaimed {
    /// The call is not `ADMITTED`: it waits, backs off, or is not the Backend's to dispatch.
    CallNotAdmitted,
    /// The registration is unknown, removed, held by another Session or past its lease.
    RegistrationNotLive,
    /// The registration has no advertised credit left.
    NoCredits,
    /// The call's policy leaves the registration's group no room for one more attempt of the op.
    GroupAtLimit,
    /// The call's queue expiry has come already: a claim does not take such an invocation, it stays queued for
    /// the `Queue` reaper.
    QueueExpired,
    /// The invocation is one the registration is kept from for now: its Session is the one the previous attempt
    /// ran on, or it prefers instance labels the registration does not carry.
    KeptFromTheRegistration,
    /// An older invocation the registration may claim waits in the group's queue or the unassigned queue, so the
    /// claim path takes it first.
    OlderInvocationWaits,
}

/// What `dispatch_and_claim` did.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "an answer is returned once and matched at once, so boxing it would only add an allocation per call"
)]
pub enum DispatchedClaim {
    /// The call was queued and claimed for the registration in one step: it went from `ADMITTED` to `RUNNING`.
    Claimed {
        moved: Moved,
        invocation: Invocation,
    },
    /// The call was dispatched as `dispatch` dispatches it, and `because` is why it was not claimed: the claim
    /// path takes over.
    Dispatched {
        transition: Transition,
        because: NotClaimed,
    },
}
