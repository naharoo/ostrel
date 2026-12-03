use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AttemptRecord, CallState, ClaimRequest, ExpiryKind, Invocation, Registration,
};
use ostrel_proto::identifiers::{AttemptRef, Ts};

use super::State;
use super::claim_replays::ClaimReplayError;
use super::expiry::attempt_entry;
use super::queues::QueuedInvocation;
use super::time::{TtlError, expires_at};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ClaimError {
    #[error("a claim needs a max of at least one invocation")]
    NoInvocations,
    #[error("the attempt lease is unusable: {0}")]
    LeaseTtl(#[from] TtlError),
    #[error(transparent)]
    Replay(#[from] ClaimReplayError),
}

impl From<ClaimError> for BackendError {
    fn from(error: ClaimError) -> Self {
        match error {
            ClaimError::Replay(replay) => replay.into(),
            ClaimError::NoInvocations | ClaimError::LeaseTtl(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// Who claims: the registration, its Session and the claiming node, and the claim's time and lease end.
struct Claimer<'a> {
    registration: &'a Registration,
    request: &'a ClaimRequest,
    now: Ts,
    lease_expires_at: Ts,
}

impl State {
    /// Claims up to `max` queued invocations for the claimer's registration, if its Session holds it, and starts
    /// their attempts. A replay by claim id returns the same invocations.
    pub(crate) fn claim(
        &mut self,
        request: ClaimRequest,
        now: Ts,
    ) -> Result<Vec<Invocation>, ClaimError> {
        let max = NonZeroU32::new(request.max).ok_or(ClaimError::NoInvocations)?;
        let lease_expires_at = expires_at(now, request.lease_ttl)?;
        if let Some(invocations) = self.claim_replays.replay(&request, now)? {
            return Ok(invocations);
        }
        let held = self
            .membership
            .held(&request.reg_id, &request.session_id, now)
            .cloned();
        let invocations = match held {
            Some(registration) => {
                let claimer = Claimer {
                    registration: &registration,
                    request: &request,
                    now,
                    lease_expires_at,
                };
                self.claim_for(&claimer, max)
            }
            None => Vec::new(),
        };
        self.claim_replays
            .remember(request, invocations.clone(), now);
        Ok(invocations)
    }

    fn claim_for(&mut self, claimer: &Claimer<'_>, max: NonZeroU32) -> Vec<Invocation> {
        let registration = claimer.registration;
        self.queues
            .take(&registration.ops, &registration.group, max, claimer.now)
            .into_iter()
            .map(|queued| self.start_attempt(claimer, queued))
            .collect()
    }

    #[expect(
        clippy::expect_used,
        reason = "a queued invocation is always of the current attempt of its QUEUED call: every transition that changes either deletes the invocation"
    )]
    fn start_attempt(&mut self, claimer: &Claimer<'_>, queued: QueuedInvocation) -> Invocation {
        let attempt_ref = queued.attempt_ref;
        let attempt = AttemptRecord {
            attempt: attempt_ref.attempt,
            group: queued.group,
            reg_id: claimer.registration.reg_id,
            session_id: claimer.request.session_id.clone(),
            node_id: claimer.request.node_id,
            labels: claimer.registration.labels.clone(),
            claimed_at: claimer.now,
            lease_expires_at: claimer.lease_expires_at,
            stopping: None,
            outcome: None,
            ended_at: None,
        };
        let started = self
            .calls
            .start_attempt(&attempt_ref, attempt)
            .expect("a queued invocation starts the current attempt of its queued call");
        self.expiry
            .remove(&attempt_entry(ExpiryKind::Queue, &attempt_ref));
        self.schedule_attempt_entry(
            ExpiryKind::AttemptLease,
            &attempt_ref,
            Some(claimer.lease_expires_at),
        );
        let timer_due =
            |timer: Option<Duration>| timer.and_then(|timer| due_after(claimer.now, timer));
        self.schedule_attempt_entry(
            ExpiryKind::AttemptTimeout,
            &attempt_ref,
            timer_due(started.attempt_timeout),
        );
        self.schedule_attempt_entry(
            ExpiryKind::Progress,
            &attempt_ref,
            timer_due(started.progress_interval),
        );
        self.publish_call_changed(attempt_ref.call_id, CallState::Running);
        started.invocation
    }

    fn schedule_attempt_entry(
        &mut self,
        kind: ExpiryKind,
        attempt_ref: &AttemptRef,
        due_at: Option<Ts>,
    ) {
        if let Some(due_at) = due_at {
            self.expiry
                .schedule(attempt_entry(kind, attempt_ref), due_at);
        }
    }
}

/// When an attempt timer started at `now` comes due; never, if that is beyond Backend time.
fn due_after(now: Ts, timer: Duration) -> Option<Ts> {
    expires_at(now, timer).ok()
}

#[cfg(test)]
#[path = "claim_test.rs"]
mod claim_test;
