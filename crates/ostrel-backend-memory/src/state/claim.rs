use std::cell::RefCell;
use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AttemptRecord, CallState, ClaimRequest, Claimed, ExpiryKind, GatedClaim, GroupRoom, Invocation,
    Registration,
};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, GroupName, OpId};
use ostrel_values::Ts;

use super::State;
use super::calls::CallsState;
use super::claim_continuation::{ContinuationError, decode, encode};
use super::claim_replays::{ClaimReplayError, ClaimedBy};
use super::expiry::{attempt_entry, call_entry};
use super::group_places::GroupPlacesState;
use super::queues::{Positions, QueuedInvocation, Sweep, Taker};
use super::time::{TtlError, due_after, expires_at};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ClaimError {
    #[error("a claim needs a max of at least one invocation")]
    NoInvocations,
    #[error("the attempt lease is unusable: {0}")]
    LeaseTtl(#[from] TtlError),
    #[error(transparent)]
    Replay(#[from] ClaimReplayError),
    #[error(transparent)]
    Continuation(#[from] ContinuationError),
}

impl From<ClaimError> for BackendError {
    fn from(error: ClaimError) -> Self {
        match error {
            ClaimError::Replay(replay) => replay.into(),
            ClaimError::NoInvocations | ClaimError::LeaseTtl(_) | ClaimError::Continuation(_) => {
                Self::Invalid {
                    detail: error.to_string(),
                }
            }
        }
    }
}

/// Who claims: the registration, its Session and the claiming node, and the claim's time and lease end.
pub(super) struct Claimer<'a> {
    pub(super) registration: &'a Registration,
    pub(super) request: &'a ClaimRequest,
    pub(super) now: Ts,
    pub(super) lease_expires_at: Ts,
}

/// Whether the call of an attempt leaves `group` room for one more attempt of `op`, by its policy's limit.
///
/// With a `room`, the attempts of the op that run on other shards count as the room says, and a limited candidate
/// whose op the room does not name has no room.
pub(super) fn group_has_room<'a>(
    calls: &'a CallsState,
    places: &'a GroupPlacesState,
    group: &'a GroupName,
    now: Ts,
    room: Option<&'a GroupRoom>,
) -> impl Fn(&OpId, &AttemptRef) -> bool + 'a {
    move |op, attempt| {
        let Some(limit) = calls.group_limit(&attempt.call_id, group) else {
            return true;
        };
        let elsewhere = match room {
            None => 0,
            Some(room) => match room.running_elsewhere(op, group) {
                Some(running) => running,
                None => return false,
            },
        };
        let running = places.running(op, group, |held| calls.holds_group_place(held, now));
        u32::try_from(running)
            .is_ok_and(|running| u64::from(running) + u64::from(elsewhere) < u64::from(limit.get()))
    }
}

impl State {
    /// Drops the record of `call_id` as a failover that lost it would: the attempts it had keep their places,
    /// which a member count reads by their leases.
    pub(crate) fn lose_call(&mut self, call_id: &CallId) {
        let leases: Vec<_> = self
            .places
            .attempts_of(call_id)
            .into_iter()
            .filter_map(|attempt| {
                let lease = self.calls.live_lease(&attempt)?;
                Some((attempt, lease))
            })
            .collect();
        self.calls.lose(call_id);
        for (attempt, lease) in leases {
            self.places.orphan(attempt, lease);
        }
    }

    /// Claims up to `max` queued invocations for the claimer's registration, if its Session holds it, and starts
    /// their attempts. A replay by claim id returns the same invocations.
    pub(crate) fn claim(&mut self, request: ClaimRequest, now: Ts) -> Result<Claimed, ClaimError> {
        Ok(self.claim_gated(request, None, now)?.claimed)
    }

    /// What the claim was answered when it was made, if it is still replayable, with nothing written.
    pub(crate) fn replay_of(
        &mut self,
        request: &ClaimRequest,
        now: Ts,
    ) -> Result<Option<Claimed>, ClaimError> {
        let Some(mut replayed) =
            self.claim_replays
                .replay(request, ClaimedBy::ClaimInvocations, now)?
        else {
            return Ok(None);
        };
        for invocation in &mut replayed.invocations {
            invocation.forwarded_token =
                self.calls.forwarded_token_of(&invocation.attempt_ref, now);
        }
        Ok(Some(replayed))
    }

    /// Whether a claim of the request may find an invocation here: false only when the Session holds its
    /// registration and nothing waits in a queue the registration reads.
    pub(crate) fn may_claim(&self, request: &ClaimRequest, now: Ts) -> bool {
        let Some(registration) = self
            .membership
            .held(&request.reg_id, &request.session_id, now)
        else {
            return true;
        };
        self.queues
            .has_queued(&registration.ops, &registration.group)
    }

    /// As [`Self::claim`], with the attempts of limited ops that run on other shards counted as `room` says when
    /// there is one; the ops whose limited candidates the claim passed over for want of room are answered.
    pub(crate) fn claim_gated(
        &mut self,
        request: ClaimRequest,
        room: Option<&GroupRoom>,
        now: Ts,
    ) -> Result<GatedClaim, ClaimError> {
        let max = NonZeroU32::new(request.max).ok_or(ClaimError::NoInvocations)?;
        let lease_expires_at = expires_at(now, request.lease_ttl)?;
        let start = match &request.continuation {
            Some(continuation) => decode(continuation, &request.reg_id)?,
            None => Positions::default(),
        };
        if let Some(replayed) = self.replay_of(&request, now)? {
            return Ok(GatedClaim {
                claimed: replayed,
                wanting: Vec::new(),
            });
        }
        let held = self
            .membership
            .held(&request.reg_id, &request.session_id, now)
            .cloned();
        let claimed = match held {
            Some(registration) => {
                if let Some(continuation) = &request.continuation
                    && !start.are_served_by(&registration)
                {
                    return Err(ContinuationError::refused(continuation, &request.reg_id).into());
                }
                let claimer = Claimer {
                    registration: &registration,
                    request: &request,
                    now,
                    lease_expires_at,
                };
                if let Some(room) = room {
                    let wanting = self.limited_ops_without_room(&claimer, max, &start, room);
                    if !wanting.is_empty() {
                        return Ok(GatedClaim {
                            claimed: Claimed::default(),
                            wanting,
                        });
                    }
                }
                self.claim_for(&claimer, max, start, room)
            }
            None => Claimed::default(),
        };
        self.membership
            .use_credits(&request.reg_id, claimed.invocations.len());
        self.claim_replays
            .remember(request, ClaimedBy::ClaimInvocations, claimed.clone(), now);
        Ok(GatedClaim {
            claimed,
            wanting: Vec::new(),
        })
    }

    /// Starts the attempts of up to `max` invocations the registration's group may take, in rounds of one
    /// invocation per op: each attempt that starts enters its op's place set of the group before the next round
    /// asks whether the group has room, so a limit is never passed by what one claim takes.
    fn claim_for(
        &mut self,
        claimer: &Claimer<'_>,
        max: NonZeroU32,
        start: Positions,
        room: Option<&GroupRoom>,
    ) -> Claimed {
        let registration = claimer.registration;
        let group = &registration.group;
        let now = claimer.now;
        let at_most = usize::try_from(max.get()).unwrap_or(usize::MAX);
        let consulted = RefCell::new(BTreeSet::<OpId>::new());
        let taker = Taker {
            ops: &registration.ops,
            group,
            session: &claimer.request.session_id,
            labels: &registration.labels,
            now,
        };
        let mut sweep = Sweep::begin(start);
        let mut started = Vec::new();
        while started.len() < at_most {
            let round = {
                let calls = &self.calls;
                let has_room = group_has_room(calls, &self.places, group, now, room);
                self.queues.take_round(
                    &mut sweep,
                    &taker,
                    at_most - started.len(),
                    |op: &OpId, attempt: &AttemptRef| {
                        if calls.group_limit(&attempt.call_id, group).is_some() {
                            consulted.borrow_mut().insert(op.clone());
                        }
                        has_room(op, attempt)
                    },
                )
            };
            for op in consulted.take() {
                let calls = &self.calls;
                self.places
                    .prune(&op, group, |attempt| calls.holds_group_place(attempt, now));
            }
            if round.is_empty() {
                break;
            }
            for queued in round {
                started.push(self.start_attempt(claimer, queued));
            }
        }
        let passed_over = sweep.met_an_invocation_kept_from_the_session();
        let continuation = sweep
            .finish()
            .map(|positions| encode(&registration.reg_id, &positions));
        Claimed {
            invocations: started,
            continuation,
            passed_over,
        }
    }

    /// The ops, with the claimer's group, that have a candidate with a group limit within the reach of the claim
    /// and that `room` does not name: read without taking anything, by following the claim as far as `max`
    /// candidates would take it.
    fn limited_ops_without_room(
        &self,
        claimer: &Claimer<'_>,
        max: NonZeroU32,
        start: &Positions,
        room: &GroupRoom,
    ) -> Vec<(OpId, GroupName)> {
        let registration = claimer.registration;
        let group = &registration.group;
        let taker = Taker {
            ops: &registration.ops,
            group,
            session: &claimer.request.session_id,
            labels: &registration.labels,
            now: claimer.now,
        };
        let calls = &self.calls;
        self.queues
            .limited_ops_in_reach(
                Sweep::begin(start.clone()),
                &taker,
                usize::try_from(max.get()).unwrap_or(usize::MAX),
                |_, attempt| calls.group_limit(&attempt.call_id, group).is_some(),
            )
            .into_iter()
            .filter(|op| room.running_elsewhere(op, group).is_none())
            .map(|op| (op, group.clone()))
            .collect()
    }

    #[expect(
        clippy::expect_used,
        reason = "a queued invocation is always of the current attempt of its QUEUED call: every transition that changes either deletes the invocation"
    )]
    pub(super) fn start_attempt(
        &mut self,
        claimer: &Claimer<'_>,
        queued: QueuedInvocation,
    ) -> Invocation {
        let attempt_ref = queued.attempt_ref;
        let attempt = |span_id| AttemptRecord {
            redelivered: false,
            attempt: attempt_ref.attempt,
            group: claimer.registration.group.clone(),
            reg_id: claimer.registration.reg_id,
            client_id: claimer.registration.client_id.clone(),
            session_id: claimer.request.session_id.clone(),
            node_id: claimer.request.node_id,
            labels: claimer.registration.labels.clone(),
            claimed_at: claimer.now,
            lease_expires_at: claimer.lease_expires_at,
            stopping: None,
            outcome: None,
            ended_at: None,
            span_id,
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
        if let Some(due) = started
            .stream_idle_timeout
            .and_then(|idle_timeout| due_after(claimer.now, idle_timeout))
        {
            self.expiry
                .schedule(call_entry(ExpiryKind::StreamIdle, attempt_ref.call_id), due);
        }
        self.places.forget_lapsed_orphans(claimer.now);
        self.places.enter(
            queued.op,
            claimer.registration.group.clone(),
            attempt_ref.clone(),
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

#[cfg(test)]
#[path = "claim_test.rs"]
mod claim_test;

#[cfg(test)]
#[path = "claim_room_test.rs"]
mod claim_room_test;
