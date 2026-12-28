use ostrel_backend::BackendError;
use ostrel_backend::types::{
    CallState, Claimed, CreditDecision, DispatchSpec, DispatchedClaim, GatedDispatch, GroupRoom,
    LocalClaim, NotClaimed, Target, Transition,
};
use ostrel_gateway_proto::identifiers::{Branch, CallId, GroupName, OpId, RegId};
use ostrel_values::Ts;

use super::State;
use super::calls::QueueCallError;
use super::calls::check_expiry;
use super::claim::{Claimer, group_has_room};
use super::claim_replays::{ClaimReplayError, ClaimedBy};
use super::queues::Taker;
use super::time::{TtlError, expires_at};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DispatchClaimError {
    #[error(
        "call {call_id} is claimed for in the queue of one group: the target is not a unicast group"
    )]
    NotAUnicastGroup { call_id: CallId },
    #[error(
        "registration {reg_id} is of group {group}, and call {call_id} is dispatched to group {target}"
    )]
    OtherGroup {
        call_id: CallId,
        reg_id: RegId,
        group: GroupName,
        target: GroupName,
    },
    #[error("registration {reg_id} does not serve op {op} of call {call_id}")]
    OpNotServed {
        call_id: CallId,
        reg_id: RegId,
        op: OpId,
    },
    #[error("the attempt lease is unusable: {0}")]
    LeaseTtl(#[from] TtlError),
    #[error(transparent)]
    Queue(#[from] QueueCallError),
    #[error(transparent)]
    Replay(#[from] ClaimReplayError),
    #[error("claim {claim_id} was made for another call than {call_id}")]
    ReusedForAnotherCall {
        claim_id: ostrel_backend::types::ClaimId,
        call_id: CallId,
    },
}

impl From<DispatchClaimError> for BackendError {
    fn from(error: DispatchClaimError) -> Self {
        match error {
            DispatchClaimError::Queue(queue) => queue.into(),
            DispatchClaimError::Replay(replay) => replay.into(),
            DispatchClaimError::ReusedForAnotherCall { .. } => Self::Conflict {
                detail: error.to_string(),
            },
            DispatchClaimError::NotAUnicastGroup { .. }
            | DispatchClaimError::OtherGroup { .. }
            | DispatchClaimError::OpNotServed { .. }
            | DispatchClaimError::LeaseTtl(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

impl State {
    /// Dispatches the call to the registration's group and claims it for the registration, in one step, when
    /// nothing keeps the claim from being made as a claim would make it; else only dispatches, and says why.
    pub(crate) fn dispatch_and_claim(
        &mut self,
        call_id: &CallId,
        spec: &DispatchSpec,
        claim: &LocalClaim,
        now: Ts,
    ) -> Result<DispatchedClaim, DispatchClaimError> {
        match self.dispatch_and_claim_gated(call_id, spec, claim, None, None, now)? {
            GatedDispatch::Answered(answer) => Ok(*answer),
            GatedDispatch::Wanting { .. } => {
                unreachable!("a step that is given no room never asks for it")
            }
        }
    }

    /// As [`Self::dispatch_and_claim`], with the credit of the registration decided where its credits are kept
    /// when `credit` says so, instead of by this shard's copy of the registration, and the attempts of the limited
    /// op that run on other shards counted as `room` says when there is one.
    pub(crate) fn dispatch_and_claim_gated(
        &mut self,
        call_id: &CallId,
        spec: &DispatchSpec,
        claim: &LocalClaim,
        credit: Option<CreditDecision>,
        room: Option<&GroupRoom>,
        now: Ts,
    ) -> Result<GatedDispatch, DispatchClaimError> {
        let Target::Group {
            branch: Branch::Unicast,
            group,
            ..
        } = &spec.target
        else {
            return Err(DispatchClaimError::NotAUnicastGroup { call_id: *call_id });
        };
        let lease_expires_at = expires_at(now, claim.lease_ttl)?;
        check_expiry(*call_id, spec)?;
        let request = claim.as_request();
        if let Some(mut replayed) =
            self.claim_replays
                .replay(&request, ClaimedBy::DispatchAndClaim, now)?
        {
            return self
                .replayed_step(call_id, &mut replayed, claim, now)
                .map(GatedDispatch::answered);
        }
        if let Some(room) = room
            && self.calls.group_limit(call_id, group).is_some()
            && let Some(stored) = self.calls.live(call_id, now)
        {
            let op = stored.admitted().op.clone();
            if room.running_elsewhere(&op, group).is_none() {
                return Ok(GatedDispatch::Wanting {
                    op,
                    group: group.clone(),
                });
            }
        }
        if let Some(because) =
            self.refusal(call_id, spec, group, claim, Gates { credit, room }, now)?
        {
            return Ok(GatedDispatch::answered(DispatchedClaim::Dispatched {
                transition: self.dispatch(call_id, spec, now)?,
                because,
            }));
        }
        let registration = self
            .membership
            .held(&claim.reg_id, &claim.session_id, now)
            .cloned();
        let (Some(registration), before) = (registration, self.calls.observe(call_id)) else {
            return Ok(GatedDispatch::answered(DispatchedClaim::Dispatched {
                transition: self.dispatch(call_id, spec, now)?,
                because: NotClaimed::RegistrationNotLive,
            }));
        };
        let Some(queued) = self
            .calls
            .queue(call_id, spec, now)?
            .and_then(|mut invocations| invocations.pop())
        else {
            return Ok(GatedDispatch::answered(DispatchedClaim::Dispatched {
                transition: Transition::Stale,
                because: NotClaimed::CallNotAdmitted,
            }));
        };
        self.drop_dispatch_entries(call_id);
        self.expiry.remove(&super::expiry::branch_entry(
            ostrel_backend::types::ExpiryKind::RetryDue,
            *call_id,
            &Branch::Unicast,
        ));
        let claimer = Claimer {
            registration: &registration,
            request: &request,
            now,
            lease_expires_at,
        };
        let invocation = self.start_attempt(&claimer, queued);
        self.membership.use_credits(&claim.reg_id, 1);
        self.claim_replays.remember(
            request,
            ClaimedBy::DispatchAndClaim,
            Claimed::complete(vec![invocation.clone()]),
            now,
        );
        let moved = self
            .calls
            .moved_since(call_id, before.as_ref())
            .ok_or(DispatchClaimError::NotAUnicastGroup { call_id: *call_id })?;
        Ok(GatedDispatch::answered(DispatchedClaim::Claimed {
            moved,
            invocation,
        }))
    }

    /// What the step answers a second time: the invocation it handed out, as found made already.
    fn replayed_step(
        &self,
        call_id: &CallId,
        replayed: &mut Claimed,
        claim: &LocalClaim,
        now: Ts,
    ) -> Result<DispatchedClaim, DispatchClaimError> {
        let Some(invocation) = replayed.invocations.pop() else {
            return Err(DispatchClaimError::ReusedForAnotherCall {
                claim_id: claim.claim_id.clone(),
                call_id: *call_id,
            });
        };
        if invocation.attempt_ref.call_id != *call_id {
            return Err(DispatchClaimError::ReusedForAnotherCall {
                claim_id: claim.claim_id.clone(),
                call_id: *call_id,
            });
        }
        let Some(stored) = self.calls.live(call_id, now) else {
            return Ok(DispatchedClaim::Dispatched {
                transition: Transition::Stale,
                because: NotClaimed::CallNotAdmitted,
            });
        };
        let forwarded_token = self.calls.forwarded_token_of(&invocation.attempt_ref, now);
        let mut moved = stored.replayed_move();
        moved.call.outcome = None;
        Ok(DispatchedClaim::Claimed {
            moved,
            invocation: ostrel_backend::types::Invocation {
                forwarded_token,
                ..invocation
            },
        })
    }

    /// Why the call is only dispatched, if it is, decided on the state the step then changes: `None` when the
    /// registration may claim the call as it is dispatched.
    fn refusal(
        &mut self,
        call_id: &CallId,
        spec: &DispatchSpec,
        group: &GroupName,
        claim: &LocalClaim,
        gates: Gates<'_>,
        now: Ts,
    ) -> Result<Option<NotClaimed>, DispatchClaimError> {
        if self.calls.dispatch_is_untimely(call_id, spec, now) {
            return Ok(Some(NotClaimed::CallNotAdmitted));
        }
        let Some(stored) = self.calls.live(call_id, now) else {
            return Ok(Some(NotClaimed::CallNotAdmitted));
        };
        let is_admitted =
            stored.state() == CallState::Admitted && stored.engine(&Branch::Unicast).is_some();
        let op = stored.admitted().op.clone();
        if let Some(known) = self.membership.known(&claim.reg_id) {
            if known.group != *group {
                return Err(DispatchClaimError::OtherGroup {
                    call_id: *call_id,
                    reg_id: claim.reg_id,
                    group: known.group.clone(),
                    target: group.clone(),
                });
            }
            if !known.ops.contains(&op) {
                return Err(DispatchClaimError::OpNotServed {
                    call_id: *call_id,
                    reg_id: claim.reg_id,
                    op,
                });
            }
        }
        if !is_admitted {
            return Ok(Some(NotClaimed::CallNotAdmitted));
        }
        let Some(registration) = self
            .membership
            .held(&claim.reg_id, &claim.session_id, now)
            .cloned()
        else {
            return Ok(Some(NotClaimed::RegistrationNotLive));
        };
        let has_credit = match gates.credit {
            Some(CreditDecision::Granted) => true,
            Some(CreditDecision::Exhausted) => false,
            None => self.membership.has_free_credit(&claim.reg_id),
        };
        if !has_credit {
            return Ok(Some(NotClaimed::NoCredits));
        }
        if self.calls.group_limit(call_id, group).is_some() {
            let calls = &self.calls;
            self.places
                .prune(&op, group, |attempt| calls.holds_group_place(attempt, now));
        }
        let has_room = group_has_room(&self.calls, &self.places, group, now, gates.room);
        if !has_room(
            &op,
            &ostrel_gateway_proto::identifiers::AttemptRef {
                call_id: *call_id,
                branch: Branch::Unicast,
                attempt: spec.attempt,
            },
        ) {
            return Ok(Some(NotClaimed::GroupAtLimit));
        }
        if spec.queue_expires_at <= now {
            return Ok(Some(NotClaimed::QueueExpired));
        }
        let avoids_the_session = spec.avoid_session.as_ref() == Some(&claim.session_id);
        let prefers_other_labels = spec
            .prefer
            .as_ref()
            .is_some_and(|prefer| !prefer.prefers(&registration.labels));
        if avoids_the_session || prefers_other_labels {
            return Ok(Some(NotClaimed::KeptFromTheRegistration));
        }
        let taker = Taker {
            ops: &registration.ops,
            group,
            session: &claim.session_id,
            labels: &registration.labels,
            now,
        };
        if self.queues.has_claimable(&taker, &has_room) {
            return Ok(Some(NotClaimed::OlderInvocationWaits));
        }
        Ok(None)
    }
}

/// What the router of shards decided for the step about the credit of the registration and the attempts of the
/// limited op on other shards.
#[derive(Clone, Copy)]
struct Gates<'a> {
    credit: Option<CreditDecision>,
    room: Option<&'a GroupRoom>,
}

#[cfg(test)]
#[path = "dispatch_claim_test.rs"]
mod dispatch_claim_test;
