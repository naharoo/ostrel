//! The registrations one Session holds, with the credits each has and the attempts its responder is running.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::ops::Bound;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{Channel, ClaimContinuation, ClaimId, RegRenewal, SessionId};
use ostrel_backend::{BackendError, CLAIM_REPLAY_WINDOW};
use ostrel_gateway_proto::identifiers::{AttemptRef, RegId};

use super::heartbeat::{AttemptHeartbeat, ProgressReport};
use super::queue_wakes::{ClaimOutcome, Enrollment, FeedTicket};
use super::queue_watch::{QueueWatch, Reopened};
use super::settings::Capacity;
use crate::capabilities::StreamsCapability;
use crate::local_seats::UnpromisedCredits;

/// The registrations of one Session, each with the credits its responder granted and the attempts the node
/// claimed for it. A node keeps one of these per Session: credits are node-local, and this is the only place
/// that says how many a registration advertises, which `renew` reports and `members()` then returns.
#[derive(Debug, Default)]
pub struct SessionRegistrations {
    held: BTreeMap<RegId, HeldRegistration>,
    /// The attempts the Backend re-homed to this Session by a resume or a heartbeat, which no claim of its own
    /// booked.
    rebound: Vec<AttemptRef>,
    /// The progress reports of the last heartbeat pass the Backend did not answer, which may have applied them:
    /// the next pass sends them again with their ids unless the attempt reports newer progress or ends.
    unanswered_reports: Box<[(AttemptRef, ProgressReport)]>,
    /// Whether the responder said it takes no more invocations: no registration holds a credit from then on.
    credits_stopped: bool,
    /// The registration `next_wake` woke last, after which the next one is looked for, so that a registration
    /// that always has a call queued cannot starve the wakes of the others.
    last_woken: Option<RegId>,
    /// Whether the responder's `Hello` listed the `streams` capability, which a registration of a streaming op needs.
    streams: StreamsCapability,
}

#[derive(Debug)]
struct HeldRegistration {
    capacity: Capacity,
    /// The credits no claim asked for, which the registration's seat claims with too.
    credits: Arc<UnpromisedCredits>,
    /// The credits the claim in flight, or the claim whose answer is unknown, asked for: the Backend may take
    /// that many for it.
    promised: u32,
    /// The ledger `promised` came from, where the claim was made before the responder gave the registration up
    /// and registered it again under the same id: the promise is not the new registration's, and each invocation
    /// the claim took spends a credit the responder granted the new one.
    promised_from: Option<Arc<UnpromisedCredits>>,
    /// The attempts the node claimed for the registration on this Session and has not seen end.
    in_flight: Vec<AttemptRef>,
    /// How many claims the Backend has answered, which numbers the next claim.
    claims: u32,
    /// The claim whose answer is unknown: the Backend may have claimed invocations for it that only a repeat
    /// of that claim returns, which it does only within its replay window.
    unanswered: Option<UnansweredClaim>,
    /// Whether the responder gave the registration up. It is kept only for the claim in `unanswered`, until a
    /// repeat of it is answered: it counts as no registration, holds no credit and takes no grant.
    released: bool,
    /// The notifications of the queues the registration claims from, where the Backend publishes them.
    queues: Option<QueueWatch>,
    /// Where the registration's last answered claim stopped, which its next claim goes on from instead of
    /// starting at the head of each queue, whether that claim is the next of the same turn or the first of the
    /// following one. A claim that fails drops it, so a continuation the Backend refuses is tried once.
    carried: Option<ClaimContinuation>,
    /// Whether a claim of the registration has begun and has not ended: the Backend may be answering it.
    claiming: bool,
}

/// A claim the Backend did not answer in a way that says what it took.
#[derive(Debug, Clone)]
struct UnansweredClaim {
    max: NonZeroU32,
    /// The continuation the claim carried, which its repeat carries too: it is the same claim.
    continuation: Option<ClaimContinuation>,
    /// The node's monotonic reading when the claim was first tried, from which its replay window runs. The
    /// Backend's window is a duration it keeps the claim for, so it is counted on a reading a step of the
    /// node's wall clock cannot move, and the node's window ends no later than the Backend's. A repeat sent just inside the
    /// node's window can still reach the Backend after its own ended, which takes it as a new claim with the
    /// old `max`: what that answer returns is booked and sent like any claim's, so nothing claimed is dropped.
    first_tried: Duration,
}

/// How the Session booked an invocation a seat took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum LocalBooking {
    /// A credit of the registration paid for it, and it counts as in flight.
    Booked,
    /// The registration is no longer held: the Session holds the attempt as a re-homed one.
    Rehomed,
    /// The registration was taken again under the same id and has no free credit for it: it is not delivered,
    /// and its lease ends the attempt.
    Uncredited,
}

/// A claim the node stopped repeating because the Backend can no longer replay it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GivenUpClaim {
    pub reg_id: RegId,
    pub claim_id: ClaimId,
}

/// The next claim of a registration: a new one while it has credits, or the repeat of one whose answer is
/// unknown, which asks for the invocations it first asked for, and carries the continuation it first carried,
/// whatever the credits are now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingClaim {
    pub claim_id: ClaimId,
    pub max: NonZeroU32,
    pub continuation: Option<ClaimContinuation>,
}

/// What a grant of credits did to a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Granted {
    /// The credits the registration has now.
    pub credits: u32,
    /// How many of the granted credits the capacity left by the attempts in flight had no room for.
    pub refused: u32,
}

/// Why a registration could not begin a claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClaimRefused {
    #[error(transparent)]
    Unknown(UnknownRegistration),
    /// A claim of the registration has begun and has not ended: a second one would carry the same claim id, which
    /// the Backend replays instead of claiming more.
    #[error("the claim of registration {reg_id} is already in flight")]
    InFlight { reg_id: RegId },
}

/// A Session frame named a registration its Session does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the Session holds no registration {reg_id}")]
pub struct UnknownRegistration {
    pub reg_id: RegId,
}

impl SessionRegistrations {
    /// The registrations of a Session whose responder lists, or not, the `streams` capability.
    pub fn listing(streams: StreamsCapability) -> Self {
        Self {
            streams,
            ..Self::default()
        }
    }

    pub fn streams(&self) -> StreamsCapability {
        self.streams
    }

    /// How many registrations the Session holds, which `responders.max_registrations_per_session` caps.
    pub fn count(&self) -> usize {
        self.held.values().filter(|held| !held.released).count()
    }

    pub fn holds(&self, reg_id: &RegId) -> bool {
        self.held.get(reg_id).is_some_and(|held| !held.released)
    }

    /// The credits of a registration the Session holds that its seat claims with.
    pub fn seat_credits(&self, reg_id: &RegId) -> Option<Arc<UnpromisedCredits>> {
        self.held_entry(reg_id)
            .map(|held| Arc::clone(&held.credits))
    }

    /// Takes the registration into the Session with no credits, or gives one it already holds its new
    /// capacity, as a re-registration of the same `reg_id` does.
    pub fn hold(&mut self, reg_id: RegId, capacity: Capacity) {
        self.held
            .entry(reg_id)
            .and_modify(|held| {
                held.capacity = capacity;
                if held.released {
                    let given_up = std::mem::take(&mut held.credits);
                    held.promised_from.get_or_insert(given_up);
                }
                held.released = false;
            })
            .or_insert_with(|| HeldRegistration {
                capacity,
                credits: Arc::default(),
                promised: 0,
                promised_from: None,
                in_flight: Vec::new(),
                claims: 0,
                unanswered: None,
                released: false,
                queues: None,
                carried: None,
                claiming: false,
            });
    }

    /// Keeps the notifications of the queues a registration claims from, for as long as the Session holds it.
    /// A registration the Session does not hold is not watched. The one registration that is held and released
    /// at once, which keeps its entry for an unanswered claim, cannot be met here: `hold` takes it back first.
    pub fn watch_queues(&mut self, reg_id: &RegId, queues: QueueWatch) {
        if let Some(held) = self.held.get_mut(reg_id) {
            held.queues = Some(queues);
            held.publish_credit();
        }
    }

    /// The registration is about to claim, which is the claim the wake it holds is for.
    pub fn claim_began(&mut self, reg_id: &RegId) -> Result<(), ClaimRefused> {
        let held = self
            .claim_entry_mut(reg_id)
            .map_err(ClaimRefused::Unknown)?;
        if held.claiming {
            return Err(ClaimRefused::InFlight { reg_id: *reg_id });
        }
        held.claiming = true;
        let repeating = held.unanswered.is_some();
        if let Some(enrollment) = self.enrollment_of(reg_id) {
            if repeating {
                enrollment.claim_repeated();
            } else {
                enrollment.claim_began();
            }
        }
        Ok(())
    }

    /// The registration's claim ended with `outcome`, which says whom it wakes next. A registration the responder
    /// gave up while the claim was in flight is let go once nothing of it is owed any more.
    pub fn claim_ended(&mut self, reg_id: &RegId, outcome: ClaimOutcome) {
        if let Some(enrollment) = self.enrollment_of(reg_id) {
            enrollment.claim_ended(outcome);
        }
        if let Some(held) = self.held.get_mut(reg_id) {
            held.claiming = false;
            if held.released && held.unanswered.is_none() {
                self.held.remove(reg_id);
            }
        }
    }

    fn enrollment_of(&self, reg_id: &RegId) -> Option<&Enrollment> {
        self.held.get(reg_id)?.queues.as_ref()?.enrollment()
    }

    /// The subscriptions to ask the Backend for: the channels of each registration whose queue watch is closed
    /// and has none being asked for. Each is asked for once until its answer comes back through
    /// [`Self::watch_reopened`].
    pub fn reopen_requests(&mut self) -> Vec<(FeedTicket, Vec<Channel>)> {
        self.held
            .iter_mut()
            .filter_map(|(reg_id, held)| {
                let queues = held.queues.as_mut()?;
                let channels = queues.reopen_request()?;
                let ticket = queues
                    .enrollment()
                    .map_or_else(|| FeedTicket::unowned(*reg_id), Enrollment::feed_ticket);
                Some((ticket, channels))
            })
            .collect()
    }

    /// Hands a registration's watch the answer to its subscription. Whether the watch is open now: it is not
    /// where the Backend refused the subscription, nor where the Session no longer holds the registration, whose
    /// answer is dropped, and the stream with it, so the Backend lets go.
    pub fn watch_reopened(&mut self, reg_id: &RegId, outcome: Reopened) -> bool {
        match self
            .held
            .get_mut(reg_id)
            .and_then(|held| held.queues.as_mut())
        {
            Some(queues) => {
                queues.reopened(outcome);
                queues.is_open()
            }
            None => false,
        }
    }

    /// Whether the registration's queue watch holds a subscription; false for a registration the Session does not
    /// hold and for one that has no queue watch.
    #[must_use]
    pub fn queue_watch_is_open(&self, reg_id: &RegId) -> bool {
        self.held
            .get(reg_id)
            .and_then(|held| held.queues.as_ref())
            .is_some_and(QueueWatch::is_open)
    }

    /// The registration a call was queued for, or whose seat gave a credit back, which then claims at once instead
    /// of at the poll interval. The registrations are looked at in turn, starting after the one woken last. It
    /// stays pending while neither happened. Dropping it loses nothing: what happened meanwhile is read by the next.
    pub async fn next_wake(&mut self) -> RegId {
        std::future::poll_fn(|context| {
            let last = self.last_woken;
            let after = last.map_or(Bound::Unbounded, Bound::Excluded);
            let woken = first_woken(self.held.range_mut((after, Bound::Unbounded)), context)
                .or_else(|| {
                    last.and_then(|last| first_woken(self.held.range_mut(..=last), context))
                });
            match woken {
                Some(reg_id) => {
                    self.last_woken = Some(reg_id);
                    std::task::Poll::Ready(reg_id)
                }
                None => std::task::Poll::Pending,
            }
        })
        .await
    }

    /// Gives the registration up. The attempts it claimed keep running on the Session, which still holds them
    /// as re-homed ones: a stop of one reaches the responder at once, and its end frees nothing of the
    /// registration. A claim of it whose answer is unknown outlives it, to be repeated until the Backend
    /// answers: it may have claimed invocations that only the repeat returns. So does a claim in flight, whose
    /// answer is booked and delivered as any claim's is.
    pub fn release(&mut self, reg_id: &RegId) -> Result<(), UnknownRegistration> {
        let held = self.entry_mut(reg_id)?;
        let running = std::mem::take(&mut held.in_flight);
        held.credits.stop();
        if held.unanswered.is_some() || held.claiming {
            held.released = true;
            held.queues = None;
        } else {
            self.held.remove(reg_id);
        }
        self.rebound.extend(running);
        Ok(())
    }

    /// Adds `credits` to the registration's, up to the capacity the attempts in flight leave free. A
    /// responder grants only what that capacity allows, so the refused part is a responder that over-granted.
    pub fn grant_more(
        &mut self,
        reg_id: &RegId,
        credits: u32,
    ) -> Result<Granted, UnknownRegistration> {
        let held = self.entry_mut(reg_id)?;
        let refused = held.credits.grant(credits, held.own_promise(), held.free());
        held.publish_credit();
        Ok(Granted {
            credits: held.held_credits(),
            refused,
        })
    }

    /// Takes every credit back, as a responder that drains asks: the registrations advertise none from the
    /// next renewal on, and what a claim whose answer is unknown asks for is not affected. Whether a grant
    /// that follows is refused is the edge's to decide, from `credits_stopped`.
    pub fn stop_credits(&mut self) {
        self.credits_stopped = true;
        for held in self.held.values() {
            held.credits.stop();
            held.publish_credit();
        }
    }

    pub fn credits_stopped(&self) -> bool {
        self.credits_stopped
    }

    /// How many invocations the registration may claim now; none while it has no credits.
    #[cfg(test)]
    pub(crate) fn claimable(
        &self,
        reg_id: &RegId,
    ) -> Result<Option<NonZeroU32>, UnknownRegistration> {
        Ok(NonZeroU32::new(self.entry(reg_id)?.held_credits()))
    }

    /// The claim the registration makes next: the repeat of one whose answer is unknown, else a new one with
    /// as many invocations as it has credits that goes on from where the last answered claim stopped, or starts
    /// at the head of each queue when that claim reached the end; none while it has neither a claim to repeat
    /// nor credits. A new claim is promised every credit it asks for, which the registration's seat then
    /// cannot take, until the claim is answered or proven not made.
    pub fn pending_claim(
        &mut self,
        session_id: &SessionId,
        reg_id: &RegId,
    ) -> Result<Option<PendingClaim>, UnknownRegistration> {
        let held = self.claim_entry_mut(reg_id)?;
        let (max, continuation) = if let Some(unanswered) = &held.unanswered {
            (Some(unanswered.max), unanswered.continuation.clone())
        } else {
            held.promised = held.promised.saturating_add(held.credits.promise_all());
            (NonZeroU32::new(held.promised), held.carried.clone())
        };
        Ok(max.map(|max| PendingClaim {
            claim_id: claim_id_of(session_id, reg_id, held.claims),
            max,
            continuation,
        }))
    }

    /// Notes that the Backend failed a claim of the registration that asked for `max` invocations and carried
    /// `continuation`, tried at the monotonic reading `now`. Only an error that says the claim was not applied says
    /// it took nothing. A lost answer, and an internal failure, which the Redis adapter reports for a script that
    /// failed after it wrote and which a script does not roll back, leave the answer unknown, from the first try of
    /// the claim on, and its repeat asks for `max` whatever the credits became meanwhile: the Backend may have
    /// claimed that many. Whether the claim was already unknown before this failure.
    pub fn claim_failed_asking_for(
        &mut self,
        reg_id: &RegId,
        error: &BackendError,
        now: Duration,
        continuation: Option<ClaimContinuation>,
        max: NonZeroU32,
    ) -> Result<bool, UnknownRegistration> {
        let held = self.claim_entry_mut(reg_id)?;
        let was_unanswered = held.unanswered.is_some();
        held.carried = None;
        match error {
            BackendError::Ambiguous { .. } | BackendError::Internal { .. } => {
                if held.unanswered.is_none() {
                    held.unanswered = Some(UnansweredClaim {
                        max,
                        continuation,
                        first_tried: now,
                    });
                }
            }
            BackendError::NotExecuted { .. }
            | BackendError::Conflict { .. }
            | BackendError::Invalid { .. } => held.settle_promise(0),
        }
        Ok(was_unanswered)
    }

    /// Stops repeating every claim whose replay window has passed at the node's monotonic reading `now`: what such a
    /// claim may have taken is recovered by the attempt's lease, as any lost delivery is. The registration then
    /// claims afresh under a new claim id, and a registration the responder gave up is gone.
    pub fn give_up_stale_claims(
        &mut self,
        session_id: &SessionId,
        now: Duration,
    ) -> Vec<GivenUpClaim> {
        let stale: Vec<RegId> = self
            .held
            .iter()
            .filter(|(_, held)| {
                held.unanswered
                    .as_ref()
                    .is_some_and(|unanswered| window_has_passed(unanswered.first_tried, now))
            })
            .map(|(reg_id, _)| *reg_id)
            .collect();
        let mut given_up = Vec::with_capacity(stale.len());
        for reg_id in stale {
            let Some(held) = self.held.get_mut(&reg_id) else {
                continue;
            };
            given_up.push(GivenUpClaim {
                reg_id,
                claim_id: claim_id_of(session_id, &reg_id, held.claims),
            });
            held.unanswered = None;
            held.settle_promise(0);
            held.claims = held.claims.wrapping_add(1);
            if held.released {
                self.held.remove(&reg_id);
            }
        }
        given_up
    }

    /// Notes where the claim the Backend just answered stopped: `None` when it reached the end of every queue.
    pub fn continue_from(&mut self, reg_id: &RegId, continuation: Option<ClaimContinuation>) {
        if let Some(held) = self.held.get_mut(reg_id) {
            held.carried = continuation;
        }
    }

    /// Whether the registration's next claim goes on from where an earlier one stopped.
    pub fn is_continuing(&self, reg_id: &RegId) -> bool {
        self.held
            .get(reg_id)
            .is_some_and(|held| held.carried.is_some())
    }

    /// The registrations whose next claim goes on from where an earlier one stopped and may be made now: they
    /// have credits, are not given up and owe no repeat, which the claim tick makes.
    pub fn continuing_claims(&self) -> Vec<RegId> {
        self.held
            .iter()
            .filter(|(_, held)| {
                held.carried.is_some()
                    && held.unanswered.is_none()
                    && held.held_credits() > 0
                    && !held.released
            })
            .map(|(reg_id, _)| *reg_id)
            .collect()
    }

    /// The registrations whose last claim has no answer, which a repeat of it settles: also one the responder
    /// gave up since.
    pub fn unanswered_claims(&self) -> Vec<RegId> {
        self.held
            .iter()
            .filter(|(_, held)| held.unanswered.is_some())
            .map(|(reg_id, _)| *reg_id)
            .collect()
    }

    /// The id of the registration's next claim. A claim the node repeats before the Backend answered one
    /// carries the same id, so the Backend replays it instead of claiming more invocations. The Session is
    /// in it because a resumed Session counts from zero again, and the Backend keeps a claim's id for a
    /// replay window that outlives the Session it was made on.
    #[cfg(test)]
    pub(crate) fn claim_id(
        &self,
        session_id: &SessionId,
        reg_id: &RegId,
    ) -> Result<ClaimId, UnknownRegistration> {
        Ok(claim_id_of(
            session_id,
            reg_id,
            self.claim_entry(reg_id)?.claims,
        ))
    }

    /// Books what a claim the Backend answered took: each attempt spends a credit and counts as in flight, the
    /// credits the claim was promised and did not take are free again, and the registration's next claim takes a
    /// new claim id. What the answered claim of a registration the
    /// responder gave up took is held by the Session as re-homed, and nothing is left of the registration. A claim
    /// made before the registration was given up and taken again under the same id spends, for each attempt, a
    /// free credit the responder granted the new registration; the attempts no credit is free for are answered,
    /// not booked and not delivered, and their lease ends them.
    pub fn claimed(
        &mut self,
        reg_id: &RegId,
        attempts: impl IntoIterator<Item = AttemptRef>,
    ) -> Result<Vec<AttemptRef>, UnknownRegistration> {
        let held = self.claim_entry_mut(reg_id)?;
        held.claims = held.claims.wrapping_add(1);
        held.unanswered = None;
        if held.released {
            self.held.remove(reg_id);
            for attempt in attempts {
                self.rebind(&attempt);
            }
            return Ok(Vec::new());
        }
        let mut uncredited = Vec::new();
        if held.promised_from.is_some() {
            for attempt in attempts {
                if held.credits.spend_one() {
                    held.in_flight.push(attempt);
                } else {
                    uncredited.push(attempt);
                }
            }
            held.settle_promise(0);
        } else {
            let before = held.in_flight.len();
            held.in_flight.extend(attempts);
            let taken = u32::try_from(held.in_flight.len() - before).unwrap_or(u32::MAX);
            held.settle_promise(taken);
        }
        held.publish_credit();
        Ok(uncredited)
    }

    /// Books an invocation the node claimed for the registration in one step with its dispatch, and handed to the
    /// Session through a seat that spent a credit of `spent_from`: it counts as in flight, as the answer of a
    /// claim does, but no claim of the registration was made, so the claims' numbering and a claim whose answer is
    /// unknown are left as they are. An attempt for a registration the Session gave up or never held stays with
    /// the Session as a re-homed one, so that its heartbeat keeps the lease. A registration given up and taken
    /// again under the same id since has a ledger of its own, whose credits the responder granted the new
    /// registration: the invocation spends one of them, and is not delivered where none is free.
    pub fn delivered_locally(
        &mut self,
        reg_id: &RegId,
        attempt: AttemptRef,
        spent_from: &Arc<UnpromisedCredits>,
    ) -> LocalBooking {
        let Some(held) = self.held.get_mut(reg_id).filter(|held| !held.released) else {
            self.rebind(&attempt);
            return LocalBooking::Rehomed;
        };
        if Arc::ptr_eq(&held.credits, spent_from) {
            held.credits.seated_invocation_booked();
        } else if !held.credits.spend_one() {
            return LocalBooking::Uncredited;
        }
        held.in_flight.push(attempt);
        held.publish_credit();
        LocalBooking::Booked
    }

    /// Whether the Session claimed or was re-homed the attempt and has not seen it end.
    pub fn holds_attempt(&self, attempt: &AttemptRef) -> bool {
        self.rebound.contains(attempt)
            || self
                .held
                .values()
                .any(|held| held.in_flight.contains(attempt))
    }

    /// Takes an attempt the Backend re-homed to the Session into the ones it holds, unless it already does.
    pub fn rebind(&mut self, attempt: &AttemptRef) {
        if !self.holds_attempt(attempt) {
            self.rebound.push(attempt.clone());
        }
    }

    /// The entries of one heartbeat pass: an attempt's own report when it has one, which replaces the report a
    /// failed pass left unanswered, and otherwise that report again. A report of an attempt the pass does not
    /// name is dropped.
    pub fn entries_of_pass(&mut self, reported: &[AttemptHeartbeat]) -> Vec<AttemptHeartbeat> {
        let mut unanswered = std::mem::take(&mut self.unanswered_reports).into_vec();
        reported
            .iter()
            .map(|entry| {
                let left = unanswered
                    .iter()
                    .position(|(attempt, _report)| *attempt == entry.attempt)
                    .map(|index| unanswered.swap_remove(index).1);
                AttemptHeartbeat {
                    attempt: entry.attempt.clone(),
                    progress: entry.progress.clone().or(left),
                }
            })
            .collect()
    }

    /// Keeps the reports of a pass the Backend did not answer, which may have applied them, to be sent again
    /// with the same ids at the next pass.
    pub fn keep_unanswered_reports(&mut self, sent: &[AttemptHeartbeat]) {
        self.unanswered_reports = sent
            .iter()
            .filter_map(|entry| Some((entry.attempt.clone(), entry.progress.clone()?)))
            .collect();
    }

    /// Frees the capacity an ended attempt held, without returning its credit: a responder grants again as
    /// its handlers finish. Whether the Session was holding the attempt.
    pub fn ended(&mut self, attempt: &AttemptRef) -> bool {
        if self
            .unanswered_reports
            .iter()
            .any(|(unanswered, _report)| unanswered == attempt)
        {
            self.unanswered_reports = std::mem::take(&mut self.unanswered_reports)
                .into_vec()
                .into_iter()
                .filter(|(unanswered, _report)| unanswered != attempt)
                .collect();
        }
        if let Some(index) = self.rebound.iter().position(|running| running == attempt) {
            self.rebound.remove(index);
            return true;
        }
        self.held
            .values_mut()
            .find_map(|held| {
                held.in_flight
                    .iter()
                    .position(|running| running == attempt)
                    .map(|index| held.in_flight.remove(index))
            })
            .is_some()
    }

    /// The registrations a claim is due for: the ones the Session holds, and the ones given up that a claim
    /// whose answer is unknown is still owed.
    pub fn claim_targets(&self) -> Vec<RegId> {
        self.held.keys().copied().collect()
    }

    /// The credits every registration of the Session advertises, for one `renew`.
    pub fn renewals(&self) -> Vec<RegRenewal> {
        self.held
            .iter()
            .filter(|(_, held)| !held.released)
            .map(|(reg_id, held)| RegRenewal {
                reg_id: *reg_id,
                advertised_credits: held.held_credits(),
            })
            .collect()
    }

    #[cfg(test)]
    fn entry(&self, reg_id: &RegId) -> Result<&HeldRegistration, UnknownRegistration> {
        self.held
            .get(reg_id)
            .filter(|held| !held.released)
            .ok_or(UnknownRegistration { reg_id: *reg_id })
    }

    fn held_entry(&self, reg_id: &RegId) -> Option<&HeldRegistration> {
        self.held.get(reg_id).filter(|held| !held.released)
    }

    fn entry_mut(&mut self, reg_id: &RegId) -> Result<&mut HeldRegistration, UnknownRegistration> {
        self.held
            .get_mut(reg_id)
            .filter(|held| !held.released)
            .ok_or(UnknownRegistration { reg_id: *reg_id })
    }

    /// The registration a claim is made for, which includes one given up while its claim is unanswered.
    #[cfg(test)]
    fn claim_entry(&self, reg_id: &RegId) -> Result<&HeldRegistration, UnknownRegistration> {
        self.held
            .get(reg_id)
            .ok_or(UnknownRegistration { reg_id: *reg_id })
    }

    fn claim_entry_mut(
        &mut self,
        reg_id: &RegId,
    ) -> Result<&mut HeldRegistration, UnknownRegistration> {
        self.held
            .get_mut(reg_id)
            .ok_or(UnknownRegistration { reg_id: *reg_id })
    }
}

/// Whether the Backend can no longer replay a claim first tried at `first_tried`, at the time `now`.
fn window_has_passed(first_tried: Duration, now: Duration) -> bool {
    now.saturating_sub(first_tried) >= CLAIM_REPLAY_WINDOW
}

/// A registration's claim id: its Session, its reg id and the number of claims the Backend has answered.
#[expect(
    clippy::expect_used,
    reason = "ids followed by a count are never the empty text, the one thing a claim id refuses"
)]
fn claim_id_of(session_id: &SessionId, reg_id: &RegId, claims: u32) -> ClaimId {
    ClaimId::try_from(format!("{session_id}/{reg_id}/{claims}"))
        .expect("a session id, a reg id and a count are never empty")
}

impl HeldRegistration {
    /// Tells the node's wake whether the registration has a credit to claim with.
    fn publish_credit(&self) {
        if let Some(enrollment) = self.queues.as_ref().and_then(QueueWatch::enrollment) {
            enrollment.credited(self.held_credits() > 0 && !self.released);
        }
    }

    /// The credits the registration holds and has not spent: the ones no claim asked for and the ones the claim it
    /// makes asked for. None once the credits stopped.
    fn held_credits(&self) -> u32 {
        if self.credits.is_stopped() {
            return 0;
        }
        self.credits.get().saturating_add(self.own_promise())
    }

    /// The promise of the registration's claim, unless that claim was made before the registration was given up
    /// and taken again.
    fn own_promise(&self) -> u32 {
        if self.promised_from.is_some() {
            0
        } else {
            self.promised
        }
    }

    /// Ends the promise of the registration's claim, which took `taken` invocations, on the ledger it came from.
    fn settle_promise(&mut self, taken: u32) {
        let promised = std::mem::take(&mut self.promised);
        match self.promised_from.take() {
            Some(given_up) => given_up.settle(promised, taken),
            None => self.credits.settle(promised, taken),
        }
    }

    /// The capacity the attempts in flight leave free, which bounds the registration's credits.
    fn free(&self) -> u32 {
        let in_flight = u32::try_from(self.in_flight.len()).unwrap_or(u32::MAX);
        self.capacity.get().saturating_sub(in_flight)
    }
}

/// The first of the registrations, in the order given, that has a call queued for it or a credit its seat gave back.
fn first_woken<'a>(
    registrations: impl Iterator<Item = (&'a RegId, &'a mut HeldRegistration)>,
    context: &mut std::task::Context<'_>,
) -> Option<RegId> {
    for (reg_id, held) in registrations {
        let enqueued = held
            .queues
            .as_mut()
            .is_some_and(|queues| queues.poll_enqueued(context).is_ready());
        if enqueued || held.credits.poll_given_back(context).is_ready() {
            return Some(*reg_id);
        }
    }
    None
}

#[cfg(test)]
#[path = "credits_test.rs"]
mod credits_test;
