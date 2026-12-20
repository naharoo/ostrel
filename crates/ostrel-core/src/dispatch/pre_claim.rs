//! The outcomes of an attempt that ended before any responder claimed it.

use ostrel_backend::types::GroupInfo;
use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

/// How an attempt ended before a responder claimed it. It is the outcome of that attempt, not of its call: the
/// retry algorithm decides what follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreClaimOutcome {
    /// No group the call may go to has a live registration.
    NoResponders,
    /// A group has live registrations, but none of them took the invocation.
    Overloaded,
    /// A Broadcast whose quorum the live groups cannot reach: the call ends before any branch exists.
    Incomplete,
}

impl PreClaimOutcome {
    /// The outcome of an invocation nobody claimed before its queue expiry: `OVERLOADED` while a group it
    /// could have been claimed from has a live registration, else `NO_RESPONDERS`. `claimable_from` names the
    /// groups it could have been claimed from, where the call or its branch limits them; `None` is every group
    /// of the op.
    pub fn unclaimed(members: &[GroupInfo], claimable_from: Option<&[GroupName]>) -> Self {
        let claimable = members
            .iter()
            .filter(|info| claimable_from.is_none_or(|groups| groups.contains(&info.group)))
            .any(|info| info.live_registrations > 0);
        if claimable {
            Self::Overloaded
        } else {
            Self::NoResponders
        }
    }

    /// The outcome as the Backend takes it: its code alone, because the Backend itself fills in the call id,
    /// the attempts made and whether the call executed.
    pub fn outcome(self) -> Outcome {
        let code = match self {
            Self::NoResponders => OutcomeCode::NoResponders,
            Self::Overloaded => OutcomeCode::Overloaded,
            Self::Incomplete => OutcomeCode::Incomplete,
        };
        Outcome {
            code: code.into(),
            ..Outcome::default()
        }
    }
}

#[cfg(test)]
#[path = "pre_claim_test.rs"]
mod pre_claim_test;
