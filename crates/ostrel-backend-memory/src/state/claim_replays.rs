use std::collections::{BTreeMap, VecDeque};

use ostrel_backend::BackendError;
use ostrel_backend::CLAIM_REPLAY_WINDOW;
use ostrel_backend::types::{ClaimId, ClaimRequest, Claimed};
use ostrel_gateway_proto::identifiers::Ts;

/// The claims of the last [`CLAIM_REPLAY_WINDOW`], by claim id, so a node retrying a claim after a lost reply
/// gets the same invocations instead of new ones.
#[derive(Debug, Default)]
pub(crate) struct ClaimReplaysState {
    claims: BTreeMap<ClaimId, ClaimReplay>,
    /// The claims in the order they were remembered, which is the order of their time since Backend time never
    /// goes back, so the ones past the window are always at the front. A claim id remembered again has an
    /// earlier entry here that the claim itself has outlived.
    by_age: VecDeque<(Ts, ClaimId)>,
}

/// The method a claim id was used by: a claim id is replayed only by the method that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimedBy {
    ClaimInvocations,
    DispatchAndClaim,
}

#[derive(Debug)]
struct ClaimReplay {
    by: ClaimedBy,
    request: ClaimRequest,
    claimed: Claimed,
    claimed_at: Ts,
}

impl ClaimReplay {
    /// Backend time never goes back, so `now` is never before `claimed_at`.
    fn is_replayable(&self, now: Ts) -> bool {
        let elapsed = now.unix_micros().abs_diff(self.claimed_at.unix_micros());
        u128::from(elapsed) < CLAIM_REPLAY_WINDOW.as_micros()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ClaimReplayError {
    #[error("claim {claim_id} was made as another claim")]
    Reused { claim_id: ClaimId },
}

impl From<ClaimReplayError> for BackendError {
    fn from(error: ClaimReplayError) -> Self {
        Self::Conflict {
            detail: error.to_string(),
        }
    }
}

impl ClaimReplaysState {
    /// The answer of an earlier claim with this claim id, if it is still replayable; a claim id reused for
    /// a different claim within the window is rejected. Claims past the window are forgotten.
    pub(crate) fn replay(
        &mut self,
        request: &ClaimRequest,
        by: ClaimedBy,
        now: Ts,
    ) -> Result<Option<Claimed>, ClaimReplayError> {
        self.forget_past_the_window(now);
        match self.claims.get(&request.claim_id) {
            None => Ok(None),
            Some(claim) if claim.by == by && claim.request.is_the_same_claim_as(request) => {
                Ok(Some(claim.claimed.clone()))
            }
            Some(_) => Err(ClaimReplayError::Reused {
                claim_id: request.claim_id.clone(),
            }),
        }
    }

    /// How many claims are remembered.
    #[cfg(test)]
    pub(crate) fn remembered(&self) -> usize {
        self.claims.len()
    }

    fn forget_past_the_window(&mut self, now: Ts) {
        while let Some((claimed_at, claim_id)) = self.by_age.front() {
            let replayable = self
                .claims
                .get(claim_id)
                .is_some_and(|claim| claim.claimed_at == *claimed_at && claim.is_replayable(now));
            if replayable {
                return;
            }
            let outlived = self
                .claims
                .get(claim_id)
                .is_some_and(|claim| claim.claimed_at != *claimed_at);
            if let Some((_, claim_id)) = self.by_age.pop_front()
                && !outlived
            {
                let _forgotten = self.claims.remove(&claim_id);
            }
        }
    }

    /// Keeps what `request` was answered, without the forwarded token of its invocations: a replay is given the
    /// token of the call as it stands then, so this cache never outlives a call's token.
    pub(crate) fn remember(
        &mut self,
        request: ClaimRequest,
        by: ClaimedBy,
        mut claimed: Claimed,
        now: Ts,
    ) {
        for invocation in &mut claimed.invocations {
            invocation.forwarded_token = None;
        }
        self.by_age.push_back((now, request.claim_id.clone()));
        self.claims.insert(
            request.claim_id.clone(),
            ClaimReplay {
                by,
                request,
                claimed,
                claimed_at: now,
            },
        );
    }
}

#[cfg(test)]
#[path = "claim_replays_test.rs"]
mod claim_replays_test;
