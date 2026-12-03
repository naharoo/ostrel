use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{ClaimId, ClaimRequest, Invocation};
use ostrel_proto::identifiers::Ts;

/// How long a claim's invocations are kept for a replay of the claim by its claim id.
pub(crate) const CLAIM_REPLAY_WINDOW: Duration = Duration::from_secs(60);

/// The claims of the last [`CLAIM_REPLAY_WINDOW`], by claim id, so a node retrying a claim after a lost reply
/// gets the same invocations instead of new ones.
#[derive(Debug, Default)]
pub(crate) struct ClaimReplaysState {
    claims: BTreeMap<ClaimId, ClaimReplay>,
}

#[derive(Debug)]
struct ClaimReplay {
    request: ClaimRequest,
    invocations: Vec<Invocation>,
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
    /// The invocations of an earlier claim with this claim id, if it is still replayable; a claim id reused for
    /// a different claim within the window is rejected. Claims past the window are forgotten.
    pub(crate) fn replay(
        &mut self,
        request: &ClaimRequest,
        now: Ts,
    ) -> Result<Option<Vec<Invocation>>, ClaimReplayError> {
        self.claims.retain(|_, claim| claim.is_replayable(now));
        match self.claims.get(&request.claim_id) {
            None => Ok(None),
            Some(claim) if claim.request == *request => Ok(Some(claim.invocations.clone())),
            Some(_) => Err(ClaimReplayError::Reused {
                claim_id: request.claim_id.clone(),
            }),
        }
    }

    pub(crate) fn remember(
        &mut self,
        request: ClaimRequest,
        invocations: Vec<Invocation>,
        now: Ts,
    ) {
        self.claims.insert(
            request.claim_id.clone(),
            ClaimReplay {
                request,
                invocations,
                claimed_at: now,
            },
        );
    }
}

#[cfg(test)]
#[path = "claim_replays_test.rs"]
mod claim_replays_test;
