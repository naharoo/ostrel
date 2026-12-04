//! The outcomes of an attempt that ended before any responder claimed it.

use ostrel_backend::types::GroupInfo;
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

/// How an attempt ended before a responder claimed it. It is the outcome of that attempt, not of its call: the
/// retry algorithm decides what follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreClaimOutcome {
    /// No group the call may go to has a live registration.
    NoResponders,
    /// A group has live registrations, but none of them took the invocation.
    Overloaded,
}

impl PreClaimOutcome {
    /// The outcome of an invocation nobody claimed before its queue expiry. A call's record does not keep the
    /// group its invocation waits in, so every group of the op stands in for that group.
    pub fn unclaimed(members: &[GroupInfo]) -> Self {
        if members.iter().any(|info| info.live_registrations > 0) {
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
