use ostrel_backend::types::{
    ClaimId, CreditDecision, DispatchSpec, DispatchedClaim, GatedDispatch, GroupRoom, LocalClaim,
    NotClaimed, Transition,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use redis::Value;

use crate::claim::{invocation, room_args};
use crate::dispatch::Dispatching;
use crate::moved::moved;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::Ttl;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DispatchClaimError {
    #[error(
        "a dispatch-and-claim of call {call_id} is to the queue of one group of a unicast call: the target is not"
    )]
    NotAUnicastGroup { call_id: CallId },
    #[error("claim {claim_id} was made as another claim")]
    Reused { claim_id: ClaimId },
}

impl From<DispatchClaimError> for BackendError {
    fn from(error: DispatchClaimError) -> Self {
        match error {
            DispatchClaimError::NotAUnicastGroup { .. } => Self::Invalid {
                detail: error.to_string(),
            },
            DispatchClaimError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
        }
    }
}

/// The dispatch of a unicast call to one group and the claim of it for one registration, in one script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DispatchClaiming<'c> {
    call_id: CallId,
    dispatching: Dispatching,
    claim: &'c LocalClaim,
    lease_ttl: Ttl,
}

impl<'c> DispatchClaiming<'c> {
    /// Checked before the call is looked up: what is wrong with the step whatever the call it is for.
    pub(crate) fn new(call_id: CallId, spec: &DispatchSpec, claim: &'c LocalClaim) -> Result<Self> {
        let dispatching = Dispatching::new(call_id, spec)?;
        if !dispatching.is_to_one_group() {
            return Err(DispatchClaimError::NotAUnicastGroup { call_id }.into());
        }
        Ok(Self {
            call_id,
            dispatching,
            claim,
            lease_ttl: crate::ttl::ttl(claim.lease_ttl)?,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        self.args_gated(None, None)
    }

    /// The arguments with the decision of the keeper of the registration's credits and the room of the limited ops
    /// that run on other shards, when the step has them.
    pub(crate) fn args_gated(
        &self,
        credit: Option<CreditDecision>,
        room: Option<&GroupRoom>,
    ) -> ScriptArgs {
        let credit = match credit {
            None => "",
            Some(CreditDecision::Granted) => "granted",
            Some(CreditDecision::Exhausted) => "exhausted",
        };
        room_args(room, self.base_args().text(credit))
    }

    fn base_args(&self) -> ScriptArgs {
        self.dispatching
            .args()
            .text(&self.claim.claim_id)
            .text(self.claim.reg_id)
            .text(&self.claim.session_id)
            .text(self.claim.node_id)
            .text(self.lease_ttl.micros())
            .text(ostrel_backend::CLAIM_REPLAY_WINDOW.as_micros())
            .text(ostrel_backend::CLAIM_PASS_BOUND)
    }

    /// What a gated step answered: the limited op it wants room named for, or what the step answers.
    pub(crate) fn gated(&self, reply: Value) -> Result<GatedDispatch> {
        let mut fields = Fields::new(ScriptName::DispatchAndClaim, reply.clone())?;
        if fields.text()? == "wanting" {
            let op = fields.parse()?;
            let group = fields.parse()?;
            fields.finish()?;
            return Ok(GatedDispatch::Wanting { op, group });
        }
        self.outcome(reply).map(GatedDispatch::answered)
    }

    pub(crate) fn outcome(&self, reply: Value) -> Result<DispatchedClaim> {
        let mut reply = Fields::new(ScriptName::DispatchAndClaim, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "claimed" => {
                let moved = moved(&mut reply, self.call_id)?;
                let lease_expires_at = reply.ts()?;
                let row = reply.nested()?;
                let invocation = invocation(row, lease_expires_at, self.lease_ttl.duration())?;
                reply.finish()?;
                Ok(DispatchedClaim::Claimed { moved, invocation })
            }
            "dispatched" => {
                let because = not_claimed(&mut reply)?;
                let kind = reply.text()?;
                let transition = match kind.as_str() {
                    "applied" => Transition::Applied(moved(&mut reply, self.call_id)?),
                    "stale" => Transition::Stale,
                    _ => return Err(reply.unknown_tag(&kind)),
                };
                reply.finish()?;
                Ok(DispatchedClaim::Dispatched {
                    transition,
                    because,
                })
            }
            "invalid" => {
                let detail = reply.text()?;
                reply.finish()?;
                Err(BackendError::Invalid { detail })
            }
            "reused" => Err(DispatchClaimError::Reused {
                claim_id: self.claim.claim_id.clone(),
            }
            .into()),
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.lease_ttl, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

fn not_claimed(reply: &mut Fields) -> Result<NotClaimed> {
    let why = reply.text()?;
    match why.as_str() {
        "call_not_admitted" => Ok(NotClaimed::CallNotAdmitted),
        "registration_not_live" => Ok(NotClaimed::RegistrationNotLive),
        "no_credits" => Ok(NotClaimed::NoCredits),
        "group_at_limit" => Ok(NotClaimed::GroupAtLimit),
        "queue_expired" => Ok(NotClaimed::QueueExpired),
        "kept_from_the_registration" => Ok(NotClaimed::KeptFromTheRegistration),
        "older_invocation_waits" => Ok(NotClaimed::OlderInvocationWaits),
        _ => Err(reply.unknown_tag(&why)),
    }
}

#[cfg(test)]
#[path = "dispatch_claim_test.rs"]
mod dispatch_claim_test;
