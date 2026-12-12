//! The Backend steps a Session has in flight, and the work that waits for a step to end.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use ostrel_core::call_log::CallLogContext;
use ostrel_core::responders::{
    AskedHeartbeat, AttemptHeartbeat, BackendError, BegunClaim, BegunHeartbeat, Claimed,
    RegistrationError, ReportedResult, ResultRefused,
};
use ostrel_proto::identifiers::{AttemptRef, RegId};
use tokio::task::{JoinError, JoinSet};
use tracing::Instrument as _;

use crate::gateway::GatewayService;
use crate::gateway::session::use_cases::Session;

/// The most steps one Session has in flight at once, with the reports and heartbeats that wait for one to end. At
/// the bound the conversation reads no frame, so a Responder that sends faster than the Backend answers waits on
/// the transport's flow control.
pub(crate) const STEPS_IN_FLIGHT: usize = 16;

/// The most steps of stream frames one Session has in flight at once, beside [`STEPS_IN_FLIGHT`]: a slow stream
/// holds at most these, and never a slot a result, a claim or a heartbeat needs.
#[expect(dead_code, reason = "the steps of stream frames use it next")]
pub(crate) const STREAM_STEPS_IN_FLIGHT: usize = 4;

/// The most frames of one attempt's stream that wait at the Session for a step ahead of them to end. At the bound
/// the Session reads no further frame.
#[expect(dead_code, reason = "the steps of stream frames use it next")]
pub(crate) const STREAM_FRAMES_PARKED: usize = 32;

/// Which claims the Session may begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claims {
    /// Every claim that is wanted.
    Any,
    /// None: the Session is ending, and writes what is in flight.
    None,
}

/// What a step that ended hands back to the conversation, which books it in the Session and writes its frames.
pub(crate) enum Done {
    Claim(BegunClaim, Result<Claimed, BackendError>),
    Report(AttemptRef, Result<(), ResultRefused>),
    Heartbeat(BegunHeartbeat, AskedHeartbeat),
}

/// What a step that ended came to: it is handed back, or the task that ran it failed.
pub(crate) type Ended = Result<Done, JoinError>;

/// A frame of the responder read and not yet begun as a step.
enum Parked {
    Report(AttemptRef, ReportedResult),
    Heartbeat(Vec<AttemptHeartbeat>),
}

/// The steps of one Session and the work that waits for them: a claim per registration, a recording per attempt
/// and one heartbeat at a time are in flight. A report or a heartbeat that must wait for a step ahead of it
/// (an earlier report or heartbeat that names one of its attempts) is kept in the order it was read, so the
/// frames of one attempt are handled in the order they were sent.
#[derive(Default)]
pub(crate) struct Flight {
    steps: JoinSet<Done>,
    claiming: BTreeSet<RegId>,
    wanted: BTreeSet<RegId>,
    recording: Vec<AttemptRef>,
    heartbeating: Option<Vec<AttemptRef>>,
    parked: VecDeque<Parked>,
    /// Stops of attempts the Session did not hold, each with the registrations whose claims were in flight when it
    /// arrived: the attempt can only come from one of those.
    kept_stops: Vec<(AttemptRef, BTreeSet<RegId>)>,
}

impl Flight {
    /// Whether the Session may read another frame: what is in flight and what waits is below the bound.
    pub(crate) fn has_room(&self) -> bool {
        self.steps.len() + self.parked.len() < STEPS_IN_FLIGHT
    }

    /// Whether another step may begin now.
    fn has_room_for_a_step(&self) -> bool {
        self.steps.len() < STEPS_IN_FLIGHT
    }

    /// Whether nothing is in flight and nothing waits for a step: what a drain waits for.
    pub(crate) fn is_idle(&self) -> bool {
        self.steps.is_empty() && self.parked.is_empty()
    }

    pub(crate) fn is_claiming(&self, reg_id: &RegId) -> bool {
        self.claiming.contains(reg_id)
    }

    /// Whether the answer of some claim is yet to be booked.
    pub(crate) fn has_a_claim_in_flight(&self) -> bool {
        !self.claiming.is_empty()
    }

    /// The registration is to claim as soon as it has no claim in flight and the Session has room for one. A
    /// registration wanted again while its claim is in flight is claimed for once more, not once for each time.
    pub(crate) fn want(&mut self, reg_id: RegId) {
        self.wanted.insert(reg_id);
    }

    /// Like [`want`](Self::want), when `wanted`.
    pub(crate) fn want_if(&mut self, wanted: bool, reg_id: RegId) {
        if wanted {
            self.want(reg_id);
        }
    }

    pub(crate) fn want_all(&mut self, reg_ids: impl IntoIterator<Item = RegId>) {
        self.wanted.extend(reg_ids);
    }

    /// The registration is not wanted any more: it is given up.
    pub(crate) fn forget(&mut self, reg_id: &RegId) {
        self.wanted.remove(reg_id);
    }

    /// A report that waits for its turn behind what was read before it and names the same attempt.
    pub(crate) fn park_report(&mut self, attempt: AttemptRef, result: ReportedResult) {
        self.parked.push_back(Parked::Report(attempt, result));
    }

    pub(crate) fn park_heartbeat(&mut self, attempts: Vec<AttemptHeartbeat>) {
        self.parked.push_back(Parked::Heartbeat(attempts));
    }

    /// A stop of an attempt the Session did not hold while claims were in flight, one of which may take it: it is
    /// told once those claims are booked.
    pub(crate) fn keep_stop(&mut self, attempt: AttemptRef) {
        if !self.kept_stops.iter().any(|(kept, _)| *kept == attempt) {
            self.kept_stops.push((attempt, self.claiming.clone()));
        }
    }

    /// The claim of `reg_id` was booked: the kept stops that waited for no other claim are due, and are dropped from
    /// the list as they are handed out.
    pub(crate) fn stops_due_after(&mut self, reg_id: &RegId) -> Vec<AttemptRef> {
        let mut due = Vec::new();
        self.kept_stops.retain_mut(|(attempt, waiting)| {
            waiting.remove(reg_id);
            if waiting.is_empty() {
                due.push(attempt.clone());
            }
            !waiting.is_empty()
        });
        due
    }

    /// The next step that ended. Nothing while no step is in flight.
    pub(crate) async fn next_ended(&mut self) -> Option<Ended> {
        let ended = self.steps.join_next().await?;
        if let Ok(done) = &ended {
            self.release(done);
        }
        Some(ended)
    }

    fn release(&mut self, done: &Done) {
        match done {
            Done::Claim(begun, _answered) => {
                self.claiming.remove(&begun.reg_id);
            }
            Done::Report(attempt, _recorded) => {
                if let Some(index) = self.recording.iter().position(|running| running == attempt) {
                    self.recording.remove(index);
                }
            }
            Done::Heartbeat(..) => self.heartbeating = None,
        }
    }

    /// Begins every step that is due and has room: the reports and the heartbeat that waited, then the claims
    /// `claims` allows of the registrations that are wanted.
    pub(crate) fn start_due(
        &mut self,
        service: &GatewayService,
        session: &mut Session,
        claims: Claims,
    ) {
        self.start_parked(service, session);
        self.start_claims(service, session, claims);
    }

    /// Begins, in the order read, every parked report and heartbeat whose attempts no step ahead of it holds: a step
    /// in flight, or an earlier frame that is parked and names one of them. Heartbeats go one at a time.
    fn start_parked(&mut self, service: &GatewayService, session: &mut Session) {
        let mut held: Vec<AttemptRef> = self.recording.clone();
        let mut heartbeat_ahead = self.heartbeating.is_some();
        if let Some(attempts) = &self.heartbeating {
            held.extend(attempts.iter().cloned());
        }
        let mut waiting = VecDeque::new();
        for parked in std::mem::take(&mut self.parked) {
            match parked {
                Parked::Report(attempt, result) => {
                    if self.has_room_for_a_step() && !held.contains(&attempt) {
                        self.record(service, session, attempt.clone(), result);
                    } else {
                        waiting.push_back(Parked::Report(attempt.clone(), result));
                    }
                    held.push(attempt);
                }
                Parked::Heartbeat(attempts) => {
                    let named: Vec<AttemptRef> =
                        attempts.iter().map(|entry| entry.attempt.clone()).collect();
                    let free = self.has_room_for_a_step()
                        && !heartbeat_ahead
                        && !named.iter().any(|attempt| held.contains(attempt));
                    held.extend(named.iter().cloned());
                    heartbeat_ahead = true;
                    if free {
                        self.begin_heartbeat(service, session, attempts, named);
                    } else {
                        waiting.push_back(Parked::Heartbeat(attempts));
                    }
                }
            }
        }
        self.parked = waiting;
    }

    fn record(
        &mut self,
        service: &GatewayService,
        session: &Session,
        attempt: AttemptRef,
        result: ReportedResult,
    ) {
        let record = Arc::clone(&service.responders.record_result);
        let session_id = session.instance.session_id.clone();
        let span = CallLogContext::of(attempt.call_id)
            .attempt(attempt.attempt)
            .span();
        self.recording.push(attempt.clone());
        self.steps.spawn(
            async move {
                let recorded = record(session_id, attempt.clone(), result).await;
                Done::Report(attempt, recorded)
            }
            .instrument(span),
        );
    }

    fn begin_heartbeat(
        &mut self,
        service: &GatewayService,
        session: &mut Session,
        attempts: Vec<AttemptHeartbeat>,
        named: Vec<AttemptRef>,
    ) {
        let begun = (service.responders.begin_heartbeat)(session, attempts);
        let ask = Arc::clone(&service.responders.ask_heartbeat);
        self.heartbeating = Some(named);
        self.steps.spawn(async move {
            let (begun, asked) = ask(begun).await;
            Done::Heartbeat(begun, asked)
        });
    }

    fn start_claims(&mut self, service: &GatewayService, session: &mut Session, claims: Claims) {
        if claims == Claims::None {
            self.wanted.clear();
            return;
        }
        for reg_id in std::mem::take(&mut self.wanted) {
            if self.claiming.contains(&reg_id) || !self.has_room_for_a_step() {
                self.wanted.insert(reg_id);
                continue;
            }
            match (service.responders.begin_claim)(session, reg_id) {
                Ok(Some(begun)) => {
                    let ask = Arc::clone(&service.responders.ask_claim);
                    self.claiming.insert(reg_id);
                    self.steps.spawn(async move {
                        let (begun, answered) = ask(begun).await;
                        Done::Claim(begun, answered)
                    });
                }
                Ok(None) => {}
                Err(
                    error @ (RegistrationError::UnknownRegistration(_)
                    | RegistrationError::ClaimInFlight { .. }),
                ) => {
                    tracing::debug!(reason = %error, "a claim was not begun");
                }
                Err(error @ RegistrationError::Backend(_)) => {
                    tracing::warn!(reason = %error, %reg_id, "a claim of a session could not be made");
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "flight_test.rs"]
mod flight_test;
