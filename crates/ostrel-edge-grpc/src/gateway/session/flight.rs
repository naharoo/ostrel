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

/// Which claims the Session may begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claims {
    /// Every claim that is wanted.
    Any,
    /// Only the repeat of a claim whose answer is unknown, as a responder that drains asks.
    RepeatsOnly,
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

/// The steps of one Session and the work that waits for them: a claim per registration, a recording per
/// attempt and one heartbeat at a time are in flight, and what must wait for one of them is kept in the order
/// it was read.
#[derive(Default)]
pub(crate) struct Flight {
    steps: JoinSet<Done>,
    claiming: BTreeSet<RegId>,
    wanted: BTreeSet<RegId>,
    recording: Vec<AttemptRef>,
    parked_reports: VecDeque<(AttemptRef, ReportedResult)>,
    heartbeating: bool,
    parked_heartbeats: VecDeque<Vec<AttemptHeartbeat>>,
}

impl Flight {
    /// Whether the Session may read another frame: what is in flight and what waits is below the bound.
    pub(crate) fn has_room(&self) -> bool {
        self.steps.len() + self.parked_reports.len() + self.parked_heartbeats.len()
            < STEPS_IN_FLIGHT
    }

    /// Whether another step may begin now.
    fn has_room_for_a_step(&self) -> bool {
        self.steps.len() < STEPS_IN_FLIGHT
    }

    /// Whether no step is in flight.
    pub(crate) fn has_no_step(&self) -> bool {
        self.steps.is_empty()
    }

    /// Whether nothing is in flight and nothing waits for a step: what a drain waits for.
    pub(crate) fn is_idle(&self) -> bool {
        self.steps.is_empty() && self.parked_reports.is_empty() && self.parked_heartbeats.is_empty()
    }

    pub(crate) fn is_claiming(&self, reg_id: &RegId) -> bool {
        self.claiming.contains(reg_id)
    }

    /// The registration is to claim as soon as it has no claim in flight and the Session has room for one. A
    /// registration wanted again while its claim is in flight is claimed for once more, not once for each time.
    pub(crate) fn want(&mut self, reg_id: RegId) {
        self.wanted.insert(reg_id);
    }

    pub(crate) fn want_all(&mut self, reg_ids: impl IntoIterator<Item = RegId>) {
        self.wanted.extend(reg_ids);
    }

    /// The registration is not wanted any more: it is given up.
    pub(crate) fn forget(&mut self, reg_id: &RegId) {
        self.wanted.remove(reg_id);
    }

    /// A report that waits for its turn. The one of an attempt that has a recording in flight, or an earlier
    /// report waiting, goes after it.
    pub(crate) fn park_report(&mut self, attempt: AttemptRef, result: ReportedResult) {
        self.parked_reports.push_back((attempt, result));
    }

    pub(crate) fn park_heartbeat(&mut self, attempts: Vec<AttemptHeartbeat>) {
        self.parked_heartbeats.push_back(attempts);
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
            Done::Heartbeat(..) => self.heartbeating = false,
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
        self.start_reports(service, session);
        self.start_heartbeat(service, session);
        self.start_claims(service, session, claims);
    }

    fn start_reports(&mut self, service: &GatewayService, session: &Session) {
        let mut blocked: Vec<AttemptRef> = self.recording.clone();
        let mut waiting = VecDeque::new();
        for (attempt, result) in std::mem::take(&mut self.parked_reports) {
            if self.has_room_for_a_step() && !blocked.contains(&attempt) {
                self.record(service, session, attempt.clone(), result);
                blocked.push(attempt);
            } else {
                blocked.push(attempt.clone());
                waiting.push_back((attempt, result));
            }
        }
        self.parked_reports = waiting;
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

    fn start_heartbeat(&mut self, service: &GatewayService, session: &mut Session) {
        if self.heartbeating || !self.has_room_for_a_step() {
            return;
        }
        let Some(attempts) = self.parked_heartbeats.pop_front() else {
            return;
        };
        let begun = (service.responders.begin_heartbeat)(session, attempts);
        let ask = Arc::clone(&service.responders.ask_heartbeat);
        self.heartbeating = true;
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
            if claims == Claims::RepeatsOnly
                && !session.registrations.unanswered_claims().contains(&reg_id)
            {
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
                Err(error @ RegistrationError::UnknownRegistration(_)) => {
                    tracing::debug!(reason = %error, "a claim named a registration the session does not hold");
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
