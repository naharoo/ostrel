//! The use cases a node runs for a responder's Session: what it registers, the credits it grants, the
//! invocations it claims and the results it reports back.
//!
//! The Session's own state is two small values the Session's owner keeps: [`SessionRegistrations`], the
//! registrations it holds with their credits, and [`SessionToken`], the access token it is authenticated by.
//! Everything else is a use case of [`ResponderSessions`], which holds no Session state of its own.

pub mod completion;
pub mod credits;
pub mod detail;
pub mod heartbeat;
pub mod invocation_types;
pub mod queue_wakes;
pub mod queue_watch;
pub mod registration;
pub mod responder_contract;
pub mod result;
pub mod serve_rule;
pub mod session_token;
pub mod settings;
pub mod time_left;

use std::sync::Arc;
use std::time::Duration;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::Backend;
use ostrel_backend::types::{AttemptProgress, ClaimRequest, RegRenewal, Registration, expires_at};
use ostrel_config::{CapsConfig, HousekeepingConfig, RespondersConfig};
use ostrel_proto::identifiers::{AttemptRef, GroupName, NodeId, OpId, RegId, Ts};
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::op_policy::ClusterPolicy;
use tokio::sync::mpsc;

pub use self::completion::{ResultAck, ResultRefused, UnreadableRecord, complete_attempt};
pub use self::credits::{
    ClaimRefused, GivenUpClaim, Granted, PendingClaim, SessionRegistrations, UnknownRegistration,
};
pub use self::heartbeat::{AttemptHeartbeat, InvalidProgressReport, ProgressReport};
pub use self::invocation_types::InvocationTypes;
pub use self::queue_wakes::{ClaimOutcome, Enrollment, FeedTicket, HandFedWakes, QueueWakes};
pub use self::queue_watch::{QueueWatch, Reopened};
pub use self::registration::{
    AcceptedRegistration, RegisterRefused, RegistrationRequest, RegistrationRules,
    accept_registration,
};
pub use self::responder_contract::{ResponderContract, ResponderContractError};
pub use self::result::ReportedResult;
pub use self::serve_rule::{ServeDenied, authorize_serve};
pub use self::session_token::{SessionToken, Unauthenticated};
pub use self::settings::{Capacity, InstanceLabels, InstanceLabelsError};
use crate::dispatch::retry_timers::RetryTimers;
use crate::dispatch::{Dispatcher, GroupDraw};
use crate::node_clock::NodeClock;
use crate::retry_decision::BackoffDraw;
use crate::span_id_draw::SpanIdDraw;
use crate::subscriptions::Subscriptions;
/// The Backend types these use cases carry, re-exported for the driving adapter that serves a Session and
/// may not depend on `ostrel-backend` itself.
pub use ostrel_backend::BackendError;
pub use ostrel_backend::types::{
    AttemptState, ClaimContinuation, Claimed, Invocation, LeaseState, ReportId, RevisionNumber,
    SessionId, SpanId,
};
pub use ostrel_backend::types::{
    Channel as BackendChannel, Event as BackendEvent, QueueGroup as BackendQueueGroup,
};

/// One responder instance's Session on this node: the Session's id and the Client its `Hello` authenticated as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponderInstance {
    pub session_id: SessionId,
    pub token: SessionToken,
}

impl ResponderInstance {
    pub fn new(session_id: SessionId, token: SessionToken) -> Self {
        Self { session_id, token }
    }
}

/// What the node tells a responder about the Session it just opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTerms {
    pub lease_ttl: Duration,
    pub heartbeat_interval: Duration,
}

/// A registration the Backend holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub reg_id: RegId,
    pub group: GroupName,
    pub ops: Vec<OpId>,
    pub capacity: Capacity,
    /// When the lease ends unless a heartbeat renews it, as this node reads Backend time. The Backend's own
    /// value arrives with the first renewal, which is the one that counts.
    pub lease_expires_at: Ts,
}

#[derive(Debug, thiserror::Error)]
pub enum RegisterError {
    #[error("the registration was refused: {}", .0.violations().join("; "))]
    Refused(RegisterRefused),
    /// The lease would end beyond the largest instant Backend time holds.
    #[error("the registration's lease ends beyond the backend time range")]
    LeaseUnrepresentable,
    #[error(transparent)]
    Backend(BackendError),
}

/// Why a Session frame about one of its registrations was not carried out.
#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    #[error(transparent)]
    UnknownRegistration(UnknownRegistration),
    #[error("the claim of registration {reg_id} is already in flight")]
    ClaimInFlight { reg_id: RegId },
    #[error(transparent)]
    Backend(BackendError),
}

impl From<ClaimRefused> for RegistrationError {
    fn from(refused: ClaimRefused) -> Self {
        match refused {
            ClaimRefused::Unknown(unknown) => Self::UnknownRegistration(unknown),
            ClaimRefused::InFlight { reg_id } => Self::ClaimInFlight { reg_id },
        }
    }
}

/// A `Hello.resume`, as the core takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeRequest {
    /// The registrations to re-bind, each naming the `reg_id` it keeps.
    pub registrations: Vec<RegistrationRequest>,
    pub in_flight: Vec<AttemptRef>,
}

/// What a resume re-bound: one answer per registration and one state per in-flight attempt, in order. A
/// responder stops sending results for an attempt reported `Gone`.
#[derive(Debug)]
pub struct Resumed {
    pub registrations: Vec<Result<Registered, RegisterRefused>>,
    pub attempts: Vec<(AttemptRef, AttemptState)>,
}

/// A claim the Session decided on, which the Backend is yet to be asked.
#[derive(Debug, Clone)]
pub struct BegunClaim {
    pub reg_id: RegId,
    pub session_id: SessionId,
    pub pending: PendingClaim,
    /// The node's monotonic reading when the claim began, from which the replay window of its answer runs.
    pub began: Duration,
}

/// What the renewal of a Session's leases and one pass of its heartbeat ask the Backend.
#[derive(Debug, Clone)]
pub struct BegunHeartbeat {
    pub session_id: SessionId,
    pub renewals: Vec<RegRenewal>,
    /// The entries of the pass: each attempt reported, with the progress it is to be sent with.
    pub sent: Vec<AttemptHeartbeat>,
}

/// What the Backend answered a heartbeat, each part on its own: the renewal and the pass fail apart.
#[derive(Debug)]
pub struct AskedHeartbeat {
    pub leases: Result<Vec<(RegId, LeaseState)>, BackendError>,
    pub states: Result<Vec<(AttemptRef, AttemptState)>, BackendError>,
}

/// What a heartbeat answers its Responder once both parts were booked.
#[derive(Debug, Clone, PartialEq)]
pub struct Heartbeated {
    pub leases: Vec<(RegId, LeaseState)>,
    pub states: Vec<(AttemptRef, AttemptState)>,
}

/// How many registrations' wake requests wait for the loop that serves them before further ones are left to the
/// `Wait` reaper.
const WAKE_QUEUE_LEN: usize = 64;

/// The most claims one turn of a registration makes in a row: claims that each stopped at the bound of what the
/// Backend passes over in a queue. A turn that reaches it returns what it took, so the Session handles its
/// frames, a Drain and its token before the next turn goes on from the continuation.
pub const CLAIM_CHAIN_BOUND: u32 = 4;

/// What a registration asks the wake loop of its node: to dispatch the calls waiting for these ops.
#[derive(Debug, Clone)]
pub struct WakeRequests(mpsc::Sender<Vec<OpId>>);

impl WakeRequests {
    /// Counts the request, then queues it, so that a request is in the tally of the requested no later than it
    /// is in the queue: the wake loop can never have served more requests than were counted, and a reader that
    /// waits for the served and the dropped to reach what it read as requested is not satisfied by a request
    /// that was queued first and counted after. A request the full queue refuses is counted as dropped.
    fn ask(&self, ops: Vec<OpId>) {
        Self::ask_with(ops, |ops| self.0.try_send(ops));
    }

    /// [`ask`](Self::ask) with the step that queues the request given, so that a test sees what is counted when
    /// the request reaches the queue.
    fn ask_with<E: std::fmt::Display>(
        ops: Vec<OpId>,
        queue: impl FnOnce(Vec<OpId>) -> Result<(), E>,
    ) {
        Self::count_request();
        if let Err(error) = queue(ops) {
            crate::armed_waits::tally(&crate::armed_waits::WAKES_DROPPED);
            tracing::warn!(%error, "the calls waiting for a registered op were not asked to be dispatched; their reaper does");
        }
    }

    fn count_request() {
        crate::armed_waits::tally(&crate::armed_waits::WAKES_REQUESTED);
    }
}

/// The wake requests of the registrations a node accepted, which one loop serves beside the Sessions.
#[derive(Debug)]
pub struct WakeQueue(mpsc::Receiver<Vec<OpId>>);

/// The two ends of a node's wake requests.
pub fn wake_channel() -> (WakeRequests, WakeQueue) {
    let (requests, queue) = mpsc::channel(WAKE_QUEUE_LEN);
    (WakeRequests(requests), WakeQueue(queue))
}

/// The responder use cases of one node. It keeps no Session state: every use case takes the Session's
/// instance and the registrations it holds.
pub struct ResponderSessions<'a> {
    backend: &'a dyn Backend,
    latest: &'a LatestRevisions,
    policy: Arc<ClusterPolicy>,
    clock: &'a NodeClock,
    cel: &'a CelCompiler,
    authz_defaults: &'a AuthzDefaultRules,
    responders: RespondersConfig,
    caps: CapsConfig,
    node_id: NodeId,
    subscriptions: Subscriptions,
    queue_wakes: Arc<QueueWakes>,
    waking: Option<Waking>,
    backoff: BackoffDraw<'a>,
    span_ids: SpanIdDraw<'a>,
    retries: RetryTimers,
}

struct Waking {
    housekeeping: HousekeepingConfig,
    requests: WakeRequests,
}

impl<'a> ResponderSessions<'a> {
    #[expect(
        clippy::too_many_arguments,
        reason = "the use cases hold every part of the node's configuration a registration is checked against"
    )]
    pub fn new(
        backend: &'a dyn Backend,
        latest: &'a LatestRevisions,
        policy: Arc<ClusterPolicy>,
        clock: &'a NodeClock,
        cel: &'a CelCompiler,
        authz_defaults: &'a AuthzDefaultRules,
        responders: &RespondersConfig,
        caps: &CapsConfig,
        node_id: NodeId,
    ) -> Self {
        Self {
            backend,
            latest,
            policy,
            clock,
            cel,
            authz_defaults,
            responders: responders.clone(),
            caps: caps.clone(),
            node_id,
            subscriptions: Subscriptions::of_node(backend.capabilities(), node_id),
            queue_wakes: Arc::new(QueueWakes::new(clock.local_shared())),
            waking: None,
            backoff: BackoffDraw::UNIFORM,
            span_ids: SpanIdDraw::RANDOM,
            retries: RetryTimers::disconnected(),
        }
    }

    /// Hands the retries the results of this node's responders schedule to `retries`, which a node's timers serve.
    #[must_use]
    pub fn arming_retries_on(self, retries: RetryTimers) -> Self {
        Self { retries, ..self }
    }

    /// Draws the jitter of the backoff of the retry a result asks for, and of the calls this node dispatches
    /// when a registration wakes them, from `backoff`, which is the uniform draw unless a node says otherwise.
    #[must_use]
    pub fn backing_off_by(self, backoff: BackoffDraw<'a>) -> Self {
        Self { backoff, ..self }
    }

    /// The ids of the progress reports this node receives from its responders are drawn with `span_ids`.
    #[must_use]
    pub fn drawing_span_ids_by(self, span_ids: SpanIdDraw<'a>) -> Self {
        Self { span_ids, ..self }
    }

    /// The registrations of this node are woken by `queue_wakes`, which a test shares between the use cases it
    /// builds one after the other, where a node builds them once.
    #[must_use]
    pub fn waking_queues_by(self, queue_wakes: Arc<QueueWakes>) -> Self {
        Self {
            queue_wakes,
            ..self
        }
    }

    /// Reads the notifications of the queues and wakes the registrations they name, for as long as the node
    /// runs.
    pub async fn serve_queue_wakes(&self) {
        self.queue_wakes.serve(self.backend).await;
    }

    /// The id of a progress report the node has just received from a responder, which stays with the report for
    /// every send of it to the Backend.
    pub fn draw_report_id(&self) -> ReportId {
        self.span_ids.draw_report_id()
    }

    /// A registration this node accepts dispatches the calls waiting for the responders of its ops at once,
    /// where otherwise their `Wait` reaper does within a recheck interval.
    #[must_use]
    pub fn waking_waiting_calls(
        mut self,
        housekeeping: &HousekeepingConfig,
        requests: WakeRequests,
    ) -> Self {
        self.waking = Some(Waking {
            housekeeping: housekeeping.clone(),
            requests,
        });
        self
    }

    /// Serves the wake requests that wait in `queue` now, and answers how many it served.
    #[cfg(test)]
    pub(crate) async fn serve_queued_wakes(&self, queue: &mut WakeQueue) -> usize {
        let mut served = 0;
        while let Ok(ops) = queue.0.try_recv() {
            self.serve_wake(&ops).await;
            served += 1;
        }
        served
    }

    /// Serves the wake requests of `queue` one after the other, for as long as a registration can ask.
    pub async fn serve_wakes(&self, mut queue: WakeQueue) {
        while let Some(ops) =
            crate::armed_waits::announced(&crate::armed_waits::WAKE_LOOP_LABEL, queue.0.recv())
                .await
        {
            self.serve_wake(&ops).await;
        }
    }

    async fn serve_wake(&self, ops: &[OpId]) {
        self.wake_waiting_calls(ops).await;
        crate::armed_waits::tally(&crate::armed_waits::WAKES_SERVED);
    }

    /// The leases and heartbeat cadence the node expects of every Session it opens.
    pub fn terms(&self) -> SessionTerms {
        SessionTerms {
            lease_ttl: self.lease_ttl(),
            heartbeat_interval: self.responders.heartbeat_interval.as_duration(),
        }
    }

    /// What an attempt has left at the node's Backend time of this instant. Nothing when the node cannot read
    /// Backend time, which leaves the responder to the deadline instant it also carries.
    pub fn time_left(&self, claimed: &Invocation) -> Option<Duration> {
        let now = self.clock.backend_now().ok()?;
        Some(time_left::time_left(
            claimed.deadline,
            claimed.attempt_deadline,
            now,
        ))
    }

    /// Registers the Session for the ops of one contract, or refuses the registration whole. Nothing reaches
    /// the Backend until every rule passed, and the Session holds the registration only once it did.
    pub async fn register(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        request: RegistrationRequest,
    ) -> Result<Registered, RegisterError> {
        let accepted = accept_registration(
            &request,
            instance.token.client(),
            held,
            &self.rules(),
            crate::node_clock::system_time(self.clock.local_wall_now()),
        )
        .map_err(RegisterError::Refused)?;
        let labels = InstanceLabels::new(request.labels.clone())
            .map_err(|error| RegisterError::Refused(RegisterRefused::Labels(error)))?;
        let lease_expires_at = self.lease_end()?;
        let mut queues = QueueWatch::of_registration(
            &self.subscriptions,
            accepted.reg_id,
            &accepted.group,
            &accepted.ops,
        );
        self.backend
            .register(Registration {
                reg_id: accepted.reg_id,
                client_id: instance.token.client().id.clone(),
                session_id: instance.session_id.clone(),
                node_id: self.node_id,
                group: accepted.group.clone(),
                ops: accepted.ops.clone(),
                capacity: accepted.capacity.get(),
                labels: labels.as_map().clone(),
                lease_ttl: self.lease_ttl(),
            })
            .await
            .map_err(|error| match error {
                BackendError::Conflict { .. } => {
                    RegisterError::Refused(RegisterRefused::RegIdTaken {
                        reg_id: accepted.reg_id,
                    })
                }
                other @ (BackendError::NotExecuted { .. }
                | BackendError::Ambiguous { .. }
                | BackendError::Invalid { .. }
                | BackendError::Internal { .. }) => RegisterError::Backend(other),
            })?;
        queues.enroll_in(&self.queue_wakes);
        held.hold(accepted.reg_id, accepted.capacity);
        held.watch_queues(&accepted.reg_id, queues);
        self.ask_for_a_wake(&accepted.ops);
        Ok(Registered {
            reg_id: accepted.reg_id,
            group: accepted.group,
            ops: accepted.ops,
            capacity: accepted.capacity,
            lease_expires_at,
        })
    }

    /// Asks the node's wake loop to dispatch the calls waiting for `ops`, and goes on at once: the registration
    /// is answered and the Session's heartbeats, results and claims are served while the calls are looked for. A
    /// request that finds the queue full is dropped, and the `Wait` reaper ends the waits it would have.
    fn ask_for_a_wake(&self, ops: &[OpId]) {
        let Some(waking) = &self.waking else {
            return;
        };
        waking.requests.ask(ops.to_vec());
    }

    /// Dispatches the calls waiting for `ops`. A call it fails to dispatch stays waiting for the `Wait` reaper.
    async fn wake_waiting_calls(&self, ops: &[OpId]) {
        let Some(waking) = &self.waking else {
            return;
        };
        let dispatcher = Dispatcher::new(
            self.backend,
            self.clock,
            &waking.housekeeping,
            GroupDraw::UNIFORM,
        )
        .backing_off_by(self.backoff)
        .drawing_span_ids_by(self.span_ids)
        .arming_retries_on(self.retries.clone());
        for op in ops {
            if let Err(error) = dispatcher.dispatch_waiting(op).await {
                tracing::warn!(%op, %error, "the calls waiting for a registered op were not dispatched; their reaper does");
            }
        }
    }

    /// Re-binds a reconnecting responder: every registration it names goes to this Session and node, and so
    /// does every attempt it still holds, so a fast-path cancel reaches the node that now runs it.
    pub async fn resume(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        request: ResumeRequest,
    ) -> Result<Resumed, RegisterError> {
        let mut registrations = Vec::with_capacity(request.registrations.len());
        for registration in request.registrations {
            match self.register(instance, held, registration).await {
                Ok(registered) => registrations.push(Ok(registered)),
                Err(RegisterError::Refused(refused)) => registrations.push(Err(refused)),
                Err(fatal) => return Err(fatal),
            }
        }
        let attempts = self
            .rebind_attempts(instance, held, &request.in_flight)
            .await
            .map_err(RegisterError::Backend)?;
        Ok(Resumed {
            registrations,
            attempts,
        })
    }

    /// Removes the registration, so its group loses it at once rather than at its lease.
    pub async fn deregister(
        &self,
        held: &mut SessionRegistrations,
        reg_id: &RegId,
    ) -> Result<(), RegistrationError> {
        held.release(reg_id)
            .map_err(RegistrationError::UnknownRegistration)?;
        self.backend
            .deregister(reg_id)
            .await
            .map_err(RegistrationError::Backend)
    }

    /// Renews the leases of the Session's registrations, advertising the credits each has. A registration the
    /// Backend no longer holds leaves the Session, so the node stops advertising credits for it.
    pub async fn renew(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
    ) -> Result<Vec<(RegId, LeaseState)>, BackendError> {
        let renewals = held.renewals();
        let answered = self.ask_to_renew(&instance.session_id, &renewals).await;
        Self::book_renewal(held, answered)
    }

    async fn ask_to_renew(
        &self,
        session_id: &SessionId,
        renewals: &[RegRenewal],
    ) -> Result<Vec<(RegId, LeaseState)>, BackendError> {
        if renewals.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .backend
            .renew(session_id, renewals)
            .await?
            .into_iter()
            .zip(renewals)
            .map(|(lease, renewal)| (renewal.reg_id, lease))
            .collect())
    }

    fn book_renewal(
        held: &mut SessionRegistrations,
        answered: Result<Vec<(RegId, LeaseState)>, BackendError>,
    ) -> Result<Vec<(RegId, LeaseState)>, BackendError> {
        let leases = answered?;
        for (reg_id, lease) in &leases {
            if matches!(lease, LeaseState::Gone) {
                let _released = held.release(reg_id);
            }
        }
        Ok(leases)
    }

    /// What a heartbeat of the Session asks the Backend, read from the registrations in one turn: the credits each
    /// advertises and the entries of the pass, which take the unanswered reports of the pass before it.
    pub fn begin_heartbeat(
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reported: &[AttemptHeartbeat],
    ) -> BegunHeartbeat {
        BegunHeartbeat {
            session_id: instance.session_id.clone(),
            renewals: held.renewals(),
            sent: Self::begin_progress(held, reported),
        }
    }

    /// Asks the Backend to renew the leases and to take the pass: the two answers are kept apart, because a
    /// failure of one is not a failure of the other.
    pub async fn ask_heartbeat(&self, begun: &BegunHeartbeat) -> AskedHeartbeat {
        AskedHeartbeat {
            leases: self.ask_to_renew(&begun.session_id, &begun.renewals).await,
            states: self.ask_progress(&begun.session_id, &begun.sent).await,
        }
    }

    /// Books both answers of a heartbeat in the registrations. Each is booked whether or not the other failed; the
    /// heartbeat has an answer for its Responder only when both did.
    pub fn finish_heartbeat(
        held: &mut SessionRegistrations,
        begun: &BegunHeartbeat,
        asked: AskedHeartbeat,
    ) -> Result<Heartbeated, BackendError> {
        let leases = Self::book_renewal(held, asked.leases);
        let states = Self::book_progress(held, &begun.sent, asked.states);
        leases.and_then(|leases| states.map(|states| Heartbeated { leases, states }))
    }

    /// Renews the attempt leases of the attempts a resume reports, re-homing each to this Session and node.
    pub async fn rebind_attempts(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        attempts: &[AttemptRef],
    ) -> Result<Vec<(AttemptRef, AttemptState)>, BackendError> {
        let reported: Vec<AttemptHeartbeat> = attempts
            .iter()
            .map(|attempt| AttemptHeartbeat {
                attempt: attempt.clone(),
                progress: None,
            })
            .collect();
        self.heartbeat_attempts(instance, held, &reported).await
    }

    /// Renews the attempt leases of the attempts a heartbeat reports, re-homing each to this Session and node
    /// and handing the Backend the progress a handler reported, which alone re-arms an attempt's progress
    /// expiry. An attempt reported `Gone` has ended and frees the capacity it held.
    pub async fn heartbeat_attempts(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reported: &[AttemptHeartbeat],
    ) -> Result<Vec<(AttemptRef, AttemptState)>, BackendError> {
        let sent = Self::begin_progress(held, reported);
        let answered = self.ask_progress(&instance.session_id, &sent).await;
        Self::book_progress(held, &sent, answered)
    }

    fn begin_progress(
        held: &mut SessionRegistrations,
        reported: &[AttemptHeartbeat],
    ) -> Vec<AttemptHeartbeat> {
        if reported.is_empty() {
            return Vec::new();
        }
        held.entries_of_pass(reported)
    }

    async fn ask_progress(
        &self,
        session_id: &SessionId,
        sent: &[AttemptHeartbeat],
    ) -> Result<Vec<(AttemptRef, AttemptState)>, BackendError> {
        if sent.is_empty() {
            return Ok(Vec::new());
        }
        let entries: Vec<AttemptProgress> = sent
            .iter()
            .map(|entry| AttemptProgress {
                attempt_ref: entry.attempt.clone(),
                session_id: session_id.clone(),
                node_id: self.node_id,
                lease_ttl: self.lease_ttl(),
                progress: entry.progress.as_ref().map(ProgressReport::reported),
            })
            .collect();
        Ok(self
            .backend
            .progress(&entries)
            .await?
            .into_iter()
            .zip(sent)
            .map(|(state, entry)| (entry.attempt.clone(), state))
            .collect())
    }

    fn book_progress(
        held: &mut SessionRegistrations,
        sent: &[AttemptHeartbeat],
        answered: Result<Vec<(AttemptRef, AttemptState)>, BackendError>,
    ) -> Result<Vec<(AttemptRef, AttemptState)>, BackendError> {
        let states = match answered {
            Ok(states) => states,
            Err(error) => {
                held.keep_unanswered_reports(sent);
                return Err(error);
            }
        };
        for (attempt, state) in &states {
            if matches!(state, AttemptState::Gone) {
                held.ended(attempt);
            } else {
                held.rebind(attempt);
            }
        }
        Ok(states)
    }

    /// What a Session that holds `attempt` is told after the Backend stopped it: the stop it records, or that
    /// the attempt ended. `None` when the Session does not hold the attempt, which is read nowhere, when another
    /// Session has taken the attempt over, and when the Backend finds it running, which a late notice of a stop
    /// that no longer stands says. Reading the call renews no lease: only the responder's own heartbeat does.
    pub async fn stopped_attempt(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        attempt: &AttemptRef,
    ) -> Result<Option<(AttemptRef, AttemptState)>, BackendError> {
        if !held.holds_attempt(attempt) {
            return Ok(None);
        }
        let record = self.backend.call(&attempt.call_id).await?;
        let live = record.as_ref().and_then(|record| {
            record
                .branches
                .iter()
                .find(|branch| branch.branch == attempt.branch)
                .and_then(|branch| {
                    branch
                        .attempts
                        .iter()
                        .find(|recorded| recorded.attempt == attempt.attempt)
                })
                .filter(|recorded| recorded.outcome.is_none())
        });
        let Some(live) = live else {
            held.ended(attempt);
            return Ok(Some((attempt.clone(), AttemptState::Gone)));
        };
        if live.session_id != instance.session_id {
            return Ok(None);
        }
        Ok(live.stopping.as_ref().map(|stopping| {
            (
                attempt.clone(),
                AttemptState::CancelRequested {
                    reason: stopping.reason.clone(),
                },
            )
        }))
    }

    /// Gives a registration its wakes, subscribing the node to the channels of its queues first where it holds
    /// no subscription to them, for at most [`QueueWatch::OPEN_BOUND`]. The Session's loop does it beside its
    /// frames, never inside a claim.
    pub async fn reopen_queue_watch(
        &self,
        ticket: FeedTicket,
        channels: &[BackendChannel],
    ) -> Reopened {
        self.queue_wakes
            .open_feed(self.backend, ticket, channels)
            .await
    }

    /// Claims as many invocations as the registration has credits, and nothing at all while it has none. Each
    /// invocation claimed spends a credit and counts as in flight until its attempt ends. A claim whose answer
    /// the Backend lost is repeated as it was made, with no credit needed, while the Backend can still replay it,
    /// and given up when it cannot: one `error!` says so, and the registration claims afresh. A repeat that fails
    /// again is not an error to report: the failure of the claim was reported once.
    pub async fn claim(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reg_id: &RegId,
    ) -> Result<Vec<Invocation>, RegistrationError> {
        let now = self.clock.local().monotonic_now();
        Self::give_up_stale_claims(instance, held, now);
        held.claim_began(reg_id)?;
        let (claimed, outcome) = self.claim_turn(instance, held, reg_id).await;
        held.claim_ended(reg_id, outcome);
        claimed
    }

    fn give_up_stale_claims(
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        now: Duration,
    ) {
        for given_up in held.give_up_stale_claims(&instance.session_id, now) {
            tracing::error!(
                claim_id = %given_up.claim_id,
                reg_id = %given_up.reg_id,
                "a claim whose answer stayed unknown past its replay window was given up; the attempts it may have taken end with their leases"
            );
        }
    }

    /// The claims of one turn of a registration and what they came to for the registrations that may be woken
    /// next.
    async fn claim_turn(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reg_id: &RegId,
    ) -> (Result<Vec<Invocation>, RegistrationError>, ClaimOutcome) {
        let mut invocations = Vec::new();
        let mut made = 0_u32;
        let mut failed = false;
        let mut passed_over = false;
        while made < CLAIM_CHAIN_BOUND && (made == 0 || held.is_continuing(reg_id)) {
            let pending = match held.pending_claim(&instance.session_id, reg_id) {
                Ok(Some(pending)) => pending,
                Ok(None) => break,
                Err(unknown) => {
                    return (
                        Err(RegistrationError::UnknownRegistration(unknown)),
                        ClaimOutcome::NotMade,
                    );
                }
            };
            made += 1;
            match self.claim_once(instance, held, reg_id, pending).await {
                Ok(Some(more)) => {
                    passed_over |= more.passed_over;
                    invocations.extend(more.invocations);
                }
                Ok(None) => {
                    failed = true;
                    break;
                }
                Err(error) if made == 1 => return (Err(error), ClaimOutcome::Failed),
                Err(error) => {
                    tracing::warn!(reason = %error, %reg_id, "a claim made again after one that stopped at the bound failed; what the earlier claims took is delivered");
                    failed = true;
                    break;
                }
            }
        }
        let outcome = Self::turn_outcome(held, reg_id, &invocations, made, failed, passed_over);
        (Ok(invocations), outcome)
    }

    /// What a turn of claims came to for the registrations that may be woken next.
    fn turn_outcome(
        held: &SessionRegistrations,
        reg_id: &RegId,
        invocations: &[Invocation],
        made: u32,
        failed: bool,
        passed_over: bool,
    ) -> ClaimOutcome {
        if !invocations.is_empty() {
            let mut taken: Vec<OpId> = Vec::new();
            for invocation in invocations {
                if !taken.contains(&invocation.op) {
                    taken.push(invocation.op.clone());
                }
            }
            ClaimOutcome::Took(taken)
        } else if held.is_continuing(reg_id) {
            ClaimOutcome::Unfinished
        } else if failed {
            ClaimOutcome::Failed
        } else if made == 0 {
            ClaimOutcome::NotMade
        } else if passed_over {
            ClaimOutcome::PassedOver
        } else {
            ClaimOutcome::TookNothing
        }
    }

    /// One claim call and what the registration records of its answer; `None` for the repeat of a claim whose
    /// answer was unknown, which failed again.
    async fn claim_once(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reg_id: &RegId,
        pending: PendingClaim,
    ) -> Result<Option<Claimed>, RegistrationError> {
        let begun = BegunClaim {
            reg_id: *reg_id,
            session_id: instance.session_id.clone(),
            pending,
            began: self.clock.local().monotonic_now(),
        };
        let answered = self.ask_claim(&begun).await;
        Self::book_claim(held, &begun, answered)
    }

    /// The next claim of a registration, decided in one turn: the claims whose replay window passed are given up, the
    /// registration is marked as claiming, and the claim it makes is read from its credits. Nothing when it has
    /// no credit and no claim to repeat. Every claim begun is ended by [`finish_claim`](Self::finish_claim), and
    /// one that is nothing to ask ends here.
    pub fn begin_claim(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reg_id: &RegId,
    ) -> Result<Option<BegunClaim>, RegistrationError> {
        let began = self.clock.local().monotonic_now();
        Self::give_up_stale_claims(instance, held, began);
        held.claim_began(reg_id)?;
        match held.pending_claim(&instance.session_id, reg_id) {
            Ok(Some(pending)) => Ok(Some(BegunClaim {
                reg_id: *reg_id,
                session_id: instance.session_id.clone(),
                pending,
                began,
            })),
            Ok(None) => {
                held.claim_ended(reg_id, ClaimOutcome::NotMade);
                Ok(None)
            }
            Err(unknown) => {
                held.claim_ended(reg_id, ClaimOutcome::NotMade);
                Err(RegistrationError::UnknownRegistration(unknown))
            }
        }
    }

    /// Asks the Backend for the claim, and reads nothing of the Session.
    pub async fn ask_claim(&self, begun: &BegunClaim) -> Result<Claimed, BackendError> {
        self.backend
            .claim_invocations(ClaimRequest {
                claim_id: begun.pending.claim_id.clone(),
                reg_id: begun.reg_id,
                session_id: begun.session_id.clone(),
                node_id: self.node_id,
                max: begun.pending.max.get(),
                lease_ttl: self.lease_ttl(),
                continuation: begun.pending.continuation.clone(),
            })
            .await
    }

    /// Books what a claim the Backend answered took, and ends the claim the registration began. The invocations it
    /// answers are the ones to deliver.
    pub fn finish_claim(
        held: &mut SessionRegistrations,
        begun: &BegunClaim,
        answered: Result<Claimed, BackendError>,
    ) -> Result<Vec<Invocation>, RegistrationError> {
        let reg_id = &begun.reg_id;
        let (answer, outcome) = match Self::book_claim(held, begun, answered) {
            Ok(Some(claimed)) => {
                let outcome = Self::turn_outcome(
                    held,
                    reg_id,
                    &claimed.invocations,
                    1,
                    false,
                    claimed.passed_over,
                );
                (Ok(claimed.invocations), outcome)
            }
            Ok(None) => (
                Ok(Vec::new()),
                Self::turn_outcome(held, reg_id, &[], 1, true, false),
            ),
            Err(error) => (Err(error), ClaimOutcome::Failed),
        };
        held.claim_ended(reg_id, outcome);
        answer
    }

    fn book_claim(
        held: &mut SessionRegistrations,
        begun: &BegunClaim,
        answered: Result<Claimed, BackendError>,
    ) -> Result<Option<Claimed>, RegistrationError> {
        let reg_id = &begun.reg_id;
        let claimed = match answered {
            Ok(claimed) => claimed,
            Err(error) => {
                let repeated = held
                    .claim_failed_asking_for(
                        reg_id,
                        &error,
                        begun.began,
                        begun.pending.continuation.clone(),
                        begun.pending.max,
                    )
                    .map_err(RegistrationError::UnknownRegistration)?;
                if repeated {
                    tracing::debug!(reason = %error, %reg_id, "the repeat of a claim whose answer is unknown failed again");
                    return Ok(None);
                }
                return Err(RegistrationError::Backend(error));
            }
        };
        held.claimed(
            reg_id,
            claimed
                .invocations
                .iter()
                .map(|invocation| invocation.attempt_ref.clone()),
        )
        .map_err(RegistrationError::UnknownRegistration)?;
        held.continue_from(reg_id, claimed.continuation.clone());
        Ok(Some(claimed))
    }

    /// The message types of an op, as the revision a call was admitted under declares them. Empty where this
    /// node cannot read them, which never keeps an invocation from its responder.
    pub async fn invocation_types(&self, op: &OpId, revision: RevisionNumber) -> InvocationTypes {
        invocation_types::invocation_types(self.backend, self.latest, op, revision).await
    }

    /// Records the result the Session reported for one of its attempts, freeing the capacity the attempt held.
    /// An attempt the Backend refuses as unknown, or whose branch or own result is already final, is over, so
    /// it leaves the Session as one that ended. Any other refusal leaves it running, to be reported again.
    pub async fn complete(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        attempt: &AttemptRef,
        reported: ReportedResult,
    ) -> Result<(), ResultRefused> {
        let recorded = self
            .record_result(&instance.session_id, attempt, reported)
            .await;
        Self::book_result(held, attempt, &recorded);
        recorded
    }

    /// Records a result in the Backend, and reads nothing of the Session.
    pub async fn record_result(
        &self,
        session_id: &SessionId,
        attempt: &AttemptRef,
        reported: ReportedResult,
    ) -> Result<(), ResultRefused> {
        complete_attempt(
            self.backend,
            self.latest,
            session_id,
            attempt,
            reported,
            &self.backoff,
            &self.retries,
        )
        .await
    }

    /// Frees the capacity of an attempt whose result the Backend answered as it does an attempt that is over.
    pub fn book_result(
        held: &mut SessionRegistrations,
        attempt: &AttemptRef,
        recorded: &Result<(), ResultRefused>,
    ) {
        if matches!(
            recorded,
            Ok(()) | Err(ResultRefused::UnknownAttempt | ResultRefused::AlreadyCompleted)
        ) {
            held.ended(attempt);
        }
    }

    fn rules(&self) -> RegistrationRules<'_> {
        RegistrationRules {
            latest: self.latest,
            policy: Arc::clone(&self.policy),
            cel: self.cel,
            authz_defaults: self.authz_defaults,
            responders: &self.responders,
            caps: &self.caps,
        }
    }

    fn lease_ttl(&self) -> Duration {
        self.responders.lease_ttl.as_duration()
    }

    /// When a lease starting now ends, as this node reads Backend time.
    fn lease_end(&self) -> Result<Ts, RegisterError> {
        let now = self
            .clock
            .backend_now()
            .map_err(|_out_of_range| RegisterError::LeaseUnrepresentable)?;
        expires_at(now, self.lease_ttl())
            .map_err(|_out_of_range| RegisterError::LeaseUnrepresentable)
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
