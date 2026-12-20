//! One Session of a responder, from its `Hello` to the moment it ends, and what the responder keeps from one
//! Session to the next: its registration, its credits and the attempts it is running.

use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use ostrel_gateway_proto::identifiers::RegId;
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::error::TrySendError;

use crate::codes::RejectReason;
use crate::gateway::{Gateway, SessionFrames, SessionStream};
use crate::responder::attempts::{Ack, Acknowledged, Attempts};
use crate::responder::ctx::Cancelled;
use crate::responder::frames::{
    self, AttemptStatus, Invoked, Served, SessionViolation, UnreadableInvocation, Welcomed,
};
use crate::responder::registrations::{ChargeError, Registrations};
use crate::responder::reported::Failed;
use crate::responder::serve::{ReadySender, ServeError};
use crate::responder::stream::Outbound;
use crate::rpc_code::RpcCode;
use crate::time::{Moment, Time, waits};
use crate::token::{AccessToken, TokenError};

/// The capability a node lists when it takes the progress a handler reports.
const PROGRESS: &str = "progress";
/// The capability a node lists when it answers a `Drain` with `Drained`.
const DRAIN_ACK: &str = "drain_ack";
/// The capability a node lists when it re-binds a reconnecting responder's registrations.
const RESUME: &str = "resume";

/// How long a responder that finished draining waits for the node to end the stream it wrote its last frames to.
const SETTLE: Duration = Duration::from_secs(2);

/// A request for the client's current token that the Session has started and not yet seen answered. The
/// Session goes on serving while it is outstanding, since the token endpoint may be slow or down.
type TokenFetch = Pin<Box<dyn Future<Output = Result<AccessToken, TokenError>> + Send>>;

/// Completes with the answer of the outstanding fetch, if there is one, and waits otherwise.
async fn fetched(fetch: &mut Option<TokenFetch>) -> Result<AccessToken, TokenError> {
    let Some(outstanding) = fetch.as_mut() else {
        return std::future::pending().await;
    };
    let token = outstanding.await;
    *fetch = None;
    token
}

/// A requested shutdown of the responder, which completes once.
pub(crate) struct Shutdown {
    signal: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    requested_at: Option<Moment>,
    drain_timeout: Duration,
    time: Time,
}

impl Shutdown {
    pub(crate) fn new(
        signal: impl Future<Output = ()> + Send + 'static,
        drain_timeout: Duration,
        time: Time,
    ) -> Self {
        Self {
            signal: Some(Box::pin(signal)),
            requested_at: None,
            drain_timeout,
            time,
        }
    }

    /// When the shutdown was requested, which each registration's drain timeout counts from.
    pub(crate) fn requested_at(&self) -> Option<Moment> {
        self.requested_at
    }

    /// When the responder stops waiting for its handlers, once a shutdown was requested: the drain timeout of
    /// the registration that waits longest.
    pub(crate) fn deadline(&self) -> Option<Moment> {
        self.requested_at.map(|at| at + self.drain_timeout)
    }

    /// Completes when the shutdown is requested, and never again after that.
    pub(crate) async fn requested(&mut self) {
        let Some(signal) = self.signal.as_mut() else {
            return std::future::pending().await;
        };
        signal.await;
        self.signal = None;
        self.requested_at = Some(self.time.now());
    }
}

/// Why a Session stopped carrying frames, with nothing wrong in what it carried.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Broken {
    #[error("the node ended the session {code:?}: {message}")]
    Rpc { code: RpcCode, message: String },
    #[error("the node closed the session")]
    Closed,
    #[error("the node sent no frame for {}s, so it is gone", without_a_frame.as_secs())]
    Silent { without_a_frame: Duration },
    /// A node that accepted the Session rpc and then said nothing. The heartbeat cannot find it, because the
    /// interval it reads is the one the Welcome carries.
    #[error("the node opened the session and sent no Welcome within {}s", within.as_secs())]
    NoWelcome { within: Duration },
    #[error("the node stopped reading the session")]
    Stalled,
    #[error("the node no longer holds the registration")]
    RegistrationLost,
}

/// How a Session ended, which decides what the responder does next.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The responder shut down in order, and the node knows.
    Drained,
    /// The responder was asked to stop before the node welcomed the Session, so this Session has nothing to
    /// drain and nothing to tell the node. What is left to do, if an earlier Session left attempts in flight,
    /// is the serve loop's to decide.
    Stopped,
    /// The node asks the responder to continue elsewhere.
    GoAway {
        wait: Duration,
    },
    Broken(Broken),
    /// What no other node would answer differently.
    Failed(ServeError),
}

fn violated(violation: SessionViolation) -> Ended {
    Ended::Failed(ServeError::Violated(violation))
}

/// What charging an invocation to a registration made of it.
enum Charged {
    To(usize),
    /// The invocation names no registration this responder holds, so the credit it used is unknown, and
    /// nothing is charged.
    ToNone,
}

fn charged(result: Result<usize, ChargeError>) -> Result<Charged, Ended> {
    match result {
        Ok(index) => Ok(Charged::To(index)),
        Err(ChargeError::Unknown { reg_id }) => {
            tracing::warn!(%reg_id, "an invocation names a registration this responder does not hold");
            Ok(Charged::ToNone)
        }
        Err(ChargeError::Unrequested(error)) => Err(violated(SessionViolation::Credits(error))),
        Err(ChargeError::Unroutable) => Ok(Charged::ToNone),
    }
}

/// What a Session is opened with: the `Hello`, and whether it asks the node to resume the last Session.
pub(crate) struct Opening {
    pub(crate) hello: wire::SessionClientFrame,
    pub(crate) resuming: bool,
}

/// The frames a responder writes to the node. A write never waits: a node that stopped reading is left.
struct Link {
    outgoing: Sender<wire::SessionClientFrame>,
}

impl Link {
    /// How many frames of a stream may be written now without crowding out the results, heartbeats and
    /// grants the Session also writes: what the connection has not taken yet leaves room for them.
    fn room_for_streams(&self) -> usize {
        self.outgoing
            .capacity()
            .saturating_sub(Self::reserved_of(&self.outgoing))
    }

    fn reserved_of(outgoing: &Sender<wire::SessionClientFrame>) -> usize {
        outgoing.max_capacity() / 8
    }

    /// Completes once the connection has taken enough for more stream frames to be written.
    fn more_room(&self) -> impl Future<Output = ()> + use<> {
        let outgoing = self.outgoing.clone();
        async move {
            let wanted = Self::reserved_of(&outgoing) + 1;
            match outgoing.reserve_many(wanted).await {
                Ok(permits) => drop(permits),
                Err(_closed) => std::future::pending().await,
            }
        }
    }

    fn send(&self, frame: wire::SessionClientFrame) -> Result<(), Ended> {
        self.outgoing.try_send(frame).map_err(|error| match error {
            TrySendError::Full(_) => Ended::Broken(Broken::Stalled),
            TrySendError::Closed(_) => Ended::Broken(Broken::Closed),
        })
    }
}

/// Closes what the responder writes and waits for the node to end its side, so that the last frames the
/// responder wrote, the results of the handlers it stopped and the deregistrations, are on the wire when the
/// responder returns: a stream dropped at once is cancelled with whatever it still holds.
async fn settle(live: Live, incoming: &mut SessionFrames, time: &Time) {
    drop(live);
    let ended = async { while next_frame(incoming).await.is_ok() {} };
    drop(time.timeout(waits::SESSION_SETTLE, SETTLE, ended).await);
}

async fn next_frame(incoming: &mut SessionFrames) -> Result<wire::SessionServerFrame, Ended> {
    match poll_fn(|context| incoming.as_mut().poll_next(context)).await {
        None => Err(Ended::Broken(Broken::Closed)),
        Some(Err(status)) => Err(Ended::Broken(Broken::Rpc {
            code: RpcCode::of(status.code()),
            message: status.message().to_owned(),
        })),
        Some(Ok(frame)) => Ok(frame),
    }
}

/// Why a Session whose stream closed ended. A write finds the stream closed when the node ended the Session
/// and the transport dropped what the responder writes; the status the node ended it with is then already
/// queued on the incoming half, behind the frames the responder had not read. Only a stream that ended with no
/// status, or still waits for one, is a closed one.
pub(crate) fn told_by_the_node(incoming: &mut SessionFrames) -> Broken {
    let mut context = Context::from_waker(Waker::noop());
    loop {
        match incoming.as_mut().poll_next(&mut context) {
            Poll::Ready(Some(Ok(_unread))) => {}
            Poll::Ready(Some(Err(status))) => {
                return Broken::Rpc {
                    code: RpcCode::of(status.code()),
                    message: status.message().to_owned(),
                };
            }
            Poll::Ready(None) | Poll::Pending => return Broken::Closed,
        }
    }
}

/// What one open Session knows that the responder does not keep.
struct Live {
    link: Link,
    welcomed: Welcomed,
    draining: Option<Draining>,
    last_heard: Moment,
}

/// Where a drain stands: each registration waits for its own handlers until its own deadline.
struct Draining {
    pending: Vec<(usize, Moment)>,
    expired: Vec<usize>,
    /// Whether the node said it claims nothing more for the Session and has sent what it had claimed.
    drained: bool,
}

impl Draining {
    fn next_due(&self) -> Option<Moment> {
        self.pending.iter().map(|(_, due)| *due).min()
    }

    /// Moves every registration whose deadline has come to the expired ones.
    fn expire(&mut self, now: Moment) {
        let (due, later): (Vec<_>, Vec<_>) = self
            .pending
            .drain(..)
            .partition(|(_, deadline)| *deadline <= now);
        self.pending = later;
        self.expired.extend(due.into_iter().map(|(index, _)| index));
    }
}

impl Live {
    fn takes_progress(&self) -> bool {
        self.welcomed.lists(PROGRESS)
    }

    /// Whether the node is done sending invocations to a draining Session: it said so, or it is a node that
    /// never says so and the responder waits for its handlers alone.
    fn node_done_sending(&self) -> bool {
        self.draining
            .as_ref()
            .is_some_and(|draining| draining.drained || !self.welcomed.lists(DRAIN_ACK))
    }
}

struct PreviousSession {
    id: String,
    resumable: bool,
}

/// The responder: what outlives any one Session.
pub(crate) struct Responder {
    gateway: Arc<Gateway>,
    registrations: Registrations,
    attempts: Attempts,
    previous: Option<PreviousSession>,
    registered_in_last_session: bool,
    ready: Option<ReadySender>,
}

impl Responder {
    pub(crate) fn new(
        gateway: Arc<Gateway>,
        registrations: Registrations,
        ready: Option<ReadySender>,
    ) -> Self {
        Self {
            attempts: Attempts::new(gateway.time().clone()),
            gateway,
            registrations,
            previous: None,
            registered_in_last_session: false,
            ready,
        }
    }

    /// The responder ended, which a program still waiting for it to be registered is told, with the reason.
    pub(crate) fn not_ready(&mut self, ended: &Result<(), ServeError>) {
        if let Some(ready) = self.ready.take() {
            drop(
                ready.send(Err(ended
                    .clone()
                    .err()
                    .unwrap_or(ServeError::StoppedBeforeReady))),
            );
        }
    }

    pub(crate) fn has_attempts(&self) -> bool {
        !self.attempts.is_empty()
    }

    /// Whether the last Session got as far as holding every registration, which is what a failure to open
    /// the next one is counted from.
    pub(crate) fn was_registered(&self) -> bool {
        self.registered_in_last_session
    }

    /// What the next Session is opened with.
    pub(crate) fn opening(&self) -> Opening {
        let resume = self.resume();
        Opening {
            resuming: resume.is_some(),
            hello: frames::hello(resume),
        }
    }

    pub(crate) async fn serve_session(
        &mut self,
        stream: SessionStream,
        resuming: bool,
        shutdown: &mut Shutdown,
    ) -> Ended {
        match self.run_session(stream, resuming, shutdown).await {
            Err(ended) => ended,
            Ok(never) => match never {},
        }
    }

    /// What reconnecting names to resume, once a node listed the capability and the responder holds a
    /// registration.
    fn resume(&self) -> Option<wire::Resume> {
        let previous = self
            .previous
            .as_ref()
            .filter(|previous| previous.resumable)?;
        let registrations = self.registrations.resumed();
        if registrations.is_empty() {
            return None;
        }
        Some(wire::Resume {
            previous_session_id: previous.id.clone(),
            registrations,
            in_flight: self
                .attempts
                .in_flight()
                .iter()
                .map(frames::wire_attempt)
                .collect(),
        })
    }

    async fn run_session(
        &mut self,
        stream: SessionStream,
        resuming: bool,
        shutdown: &mut Shutdown,
    ) -> Result<Infallible, Ended> {
        self.registered_in_last_session = false;
        let SessionStream {
            outgoing,
            mut incoming,
        } = stream;
        let ended = self
            .carry(Link { outgoing }, &mut incoming, resuming, shutdown)
            .await;
        self.attempts.abort_streams();
        match ended {
            Err(Ended::Broken(Broken::Closed)) => {
                Err(Ended::Broken(told_by_the_node(&mut incoming)))
            }
            other => other,
        }
    }

    async fn carry(
        &mut self,
        link: Link,
        incoming: &mut SessionFrames,
        resuming: bool,
        shutdown: &mut Shutdown,
    ) -> Result<Infallible, Ended> {
        let welcomed =
            frames::first_welcome(self.first_frame(incoming, shutdown).await?).map_err(violated)?;
        self.begin(&welcomed, resuming, &link)?;
        let mut live = Live {
            link,
            welcomed,
            draining: None,
            last_heard: self.gateway.time().now(),
        };
        let ended = self.exchange(&mut live, incoming, shutdown, resuming).await;
        if matches!(ended, Err(Ended::Drained)) {
            settle(live, incoming, self.gateway.time()).await;
        }
        ended
    }

    /// The Welcome a node owes the Session it opened, within the bound an attempt to open one has. A node, or
    /// a proxy in front of it, that accepts the stream and then sends nothing is the one silence no later wait
    /// finds: the heartbeat's interval and the lease are what the Welcome carries. A stop is answered here
    /// too, because this is the only frame a Session waits for before it has anything to drain.
    async fn first_frame(
        &self,
        incoming: &mut SessionFrames,
        shutdown: &mut Shutdown,
    ) -> Result<wire::SessionServerFrame, Ended> {
        let within = self.gateway.bounds().session_open_cap;
        let time = self.gateway.time().clone();
        tokio::select! {
            biased;
            frame = time.timeout(waits::SESSION_WELCOME, within, next_frame(incoming)) => {
                frame.unwrap_or(Err(Ended::Broken(Broken::NoWelcome { within })))
            }
            () = shutdown.requested() => Err(Ended::Stopped),
        }
    }

    /// What a welcomed Session starts with: the node's view of the attempts, no credits, and a registration
    /// for each one the node does not re-bind.
    fn begin(&mut self, welcomed: &Welcomed, resuming: bool, link: &Link) -> Result<(), Ended> {
        if welcomed.sdk_status() == wire::SdkStatus::Deprecated {
            tracing::warn!("the node serves this sdk release only as deprecated");
        }
        self.previous = Some(PreviousSession {
            id: welcomed.session_id().to_owned(),
            resumable: welcomed.lists(RESUME),
        });
        self.registrations.new_session();
        for attempt in welcomed.gone() {
            self.attempts.gone(attempt);
        }
        let registers = if resuming && welcomed.lists(RESUME) {
            self.registrations.unbound_registers()
        } else {
            self.registrations.fresh_registers()
        };
        for register in registers {
            link.send(frames::register(register))?;
        }
        Ok(())
    }

    async fn exchange(
        &mut self,
        live: &mut Live,
        incoming: &mut SessionFrames,
        shutdown: &mut Shutdown,
        resuming: bool,
    ) -> Result<Infallible, Ended> {
        let interval = live.welcomed.heartbeat_interval();
        self.attempts.resend_within(interval);
        let time = self.gateway.time().clone();
        let mut beat = time.interval_at(waits::SESSION_HEARTBEAT, time.now() + interval, interval);
        // The node publishes a stop only to the Sessions it has open, so what stopped while this responder had
        // none is told by the first heartbeat, which cannot wait an interval. It waits for the node to confirm
        // the registrations and for their credits to be granted, because a heartbeat advertises the credits
        // the responder holds, and one written before them leaves the responder advertising none until the
        // next.
        let mut first_beat_owed = resuming;
        let wake = self.attempts.progress_wake();
        let mut authenticated_with = self.gateway.current_token().await.ok();
        let mut renewal: Option<TokenFetch> = None;
        loop {
            if live.draining.is_none()
                && let Some(asked) = shutdown.requested_at()
            {
                live.link.send(frames::drain())?;
                live.draining = Some(Draining {
                    pending: self.registrations.drain_deadlines(asked),
                    expired: Vec::new(),
                    drained: false,
                });
            }
            self.attempts.retry_due(time.now());
            self.flush(live)?;
            if first_beat_owed && self.registrations.all_confirmed() {
                first_beat_owed = false;
                self.beat(live)?;
                beat.reset();
            }
            if live.node_done_sending() && self.attempts.is_empty() {
                return Err(self.finish(live, Ok(())));
            }
            let progress_due = if self.registrations.all_confirmed() {
                self.attempts.next_progress_due(time.now())
            } else {
                None
            };
            let retry_due = self.attempts.next_retry_due();
            let drain_due = live.draining.as_ref().and_then(Draining::next_due);
            let more_room = live.link.more_room();
            let stream_backlog =
                self.registrations.all_confirmed() && self.attempts.has_stream_backlog();
            tokio::select! {
                frame = next_frame(incoming) => {
                    live.last_heard = time.now();
                    let served = Served::of(frame?).map_err(violated)?;
                    self.handle(served, live)?;
                }
                _finished = self.attempts.finish_next() => {}
                _tick = beat.tick() => {
                    self.beat(live)?;
                    renewal.get_or_insert_with(|| {
                        let gateway = Arc::clone(&self.gateway);
                        Box::pin(async move { gateway.current_token().await })
                    });
                }
                token = fetched(&mut renewal) => Self::reauthenticate(token, live, &mut authenticated_with)?,
                () = time.sleep_until(waits::SESSION_PROGRESS, progress_due.unwrap_or(Moment::START)), if progress_due.is_some() => {}
                () = time.sleep_until(waits::SESSION_RESULT_RETRY, retry_due.unwrap_or(Moment::START)), if retry_due.is_some() => {}
                () = wake.notified() => {}
                () = more_room, if stream_backlog => {}
                () = shutdown.requested(), if live.draining.is_none() => {}
                () = time.sleep_until(waits::SESSION_DRAIN, drain_due.unwrap_or(Moment::START)), if drain_due.is_some() => {
                    if let Some(ended) = self.drain_expired(live) {
                        return Err(ended);
                    }
                }
            }
        }
    }

    /// The registrations whose drain timeout came have their handlers stopped. The Session ends once no
    /// attempt is left that a registration still waiting for its handlers owns and the node is done sending
    /// invocations, or when the longest drain timeout comes, whatever the node said.
    fn drain_expired(&mut self, live: &mut Live) -> Option<Ended> {
        let draining = live.draining.as_mut()?;
        draining.expire(self.gateway.time().now());
        let everyone_expired = draining.pending.is_empty();
        let expired = draining.expired.clone();
        self.attempts.stop_for_drain(|attempt| {
            everyone_expired || self.registrations.owned_by(&expired, attempt)
        });
        let flushed = self.flush(live);
        let waiting = self
            .attempts
            .in_flight()
            .iter()
            .any(|attempt| !self.registrations.owned_by(&expired, attempt));
        (everyone_expired || (!waiting && live.node_done_sending()))
            .then(|| self.finish(live, flushed))
    }

    /// Writes what is due: results, then the credits each registration's capacity leaves free, then progress.
    /// Nothing is written until the node holds every registration.
    fn flush(&mut self, live: &Live) -> Result<(), Ended> {
        if !self.registrations.all_confirmed() {
            return Ok(());
        }
        for (attempt, frame) in self
            .attempts
            .take_stream_frames(live.link.room_for_streams())
        {
            live.link.send(match frame {
                Outbound::Item { seq, payload } => frames::stream_item(&attempt, seq, payload),
                Outbound::Credits { items, bytes } => {
                    frames::stream_credits(&attempt, items, bytes)
                }
            })?;
        }
        for (attempt, reported) in self.attempts.due_results() {
            live.link.send(frames::result(&attempt, &reported))?;
        }
        if live.draining.is_none() {
            for (reg_id, credits) in self.registrations.grants(&self.attempts.in_flight()) {
                live.link.send(frames::grant(reg_id, credits))?;
            }
        }
        for (attempt, progress) in self.attempts.due_progress(self.gateway.time().now()) {
            if live.takes_progress() {
                live.link
                    .send(frames::progress_heartbeat(&attempt, &progress))?;
            }
        }
        Ok(())
    }

    /// The end of a drain: every registration is given up and the Session closed, unless writing failed.
    fn finish(&self, live: &Live, written: Result<(), Ended>) -> Ended {
        let deregistered = written.and_then(|()| {
            self.registrations
                .reg_ids()
                .into_iter()
                .try_for_each(|reg_id| live.link.send(frames::deregister(reg_id)))
        });
        deregistered.err().unwrap_or(Ended::Drained)
    }

    fn beat(&mut self, live: &Live) -> Result<(), Ended> {
        let silent = self
            .gateway
            .time()
            .now()
            .saturating_duration_since(live.last_heard);
        if silent >= live.welcomed.lease_ttl() {
            return Err(Ended::Broken(Broken::Silent {
                without_a_frame: silent,
            }));
        }
        live.link
            .send(frames::heartbeat(&self.attempts.in_flight()))
    }

    /// Tells the node of a token the client renewed since the Session was authenticated.
    fn reauthenticate(
        token: Result<AccessToken, TokenError>,
        live: &Live,
        authenticated_with: &mut Option<AccessToken>,
    ) -> Result<(), Ended> {
        match token {
            Ok(token) if authenticated_with.as_ref() != Some(&token) => {
                live.link.send(frames::reauth(&token))?;
                *authenticated_with = Some(token);
            }
            Ok(_still_fresh) => {}
            Err(error) => tracing::warn!("the session could not be re-authenticated: {error}"),
        }
        Ok(())
    }

    fn handle(&mut self, served: Served, live: &mut Live) -> Result<(), Ended> {
        match served {
            Served::Welcome(_) => Err(violated(SessionViolation::WelcomeTwice)),
            Served::Registered { reg_ref, reg_id } => {
                self.registered(&reg_ref, reg_id);
                Ok(())
            }
            Served::RegisterFailed {
                reg_ref,
                reason,
                violations,
            } => Err(self.refused(live, &reg_ref, reason, violations)),
            Served::Invocation(invoked) => self.invoked(*invoked),
            Served::UnreadableInvocation(unreadable) => self.unreadable(unreadable),
            Served::HeartbeatAck {
                registrations,
                attempts,
            } => self.acked(&registrations, attempts),
            Served::ResultAck {
                attempt,
                accepted,
                retry,
            } => {
                match self
                    .attempts
                    .acknowledged(&attempt, Ack { accepted, retry })
                {
                    Acknowledged::Refused => tracing::info!(
                        call_id = %attempt.call_id,
                        "the node refused the result of an attempt for good"
                    ),
                    Acknowledged::Unknown => tracing::debug!(
                        call_id = %attempt.call_id,
                        "the node answered a result this responder holds none of"
                    ),
                    Acknowledged::Accepted | Acknowledged::SendAgain => {}
                }
                Ok(())
            }
            Served::Cancel { attempt, reason } => {
                self.attempts
                    .stop(&attempt, Cancelled::Requested { reason });
                Ok(())
            }
            Served::ReAuthed => {
                tracing::debug!("the node renewed the session's authentication");
                Ok(())
            }
            Served::GoAway { reconnect_after } => Err(Ended::GoAway {
                wait: reconnect_after.unwrap_or_default(),
            }),
            Served::StreamItem {
                attempt,
                seq,
                payload,
            } => {
                self.attempts.stream_item(&attempt, seq, payload);
                Ok(())
            }
            Served::StreamCredits {
                attempt,
                items,
                bytes,
            } => {
                self.attempts.stream_credits(&attempt, items, bytes);
                Ok(())
            }
            Served::StreamHalfClose { attempt, seq } => {
                self.attempts.stream_half_close(&attempt, seq);
                Ok(())
            }
            Served::StreamEnd {
                attempt,
                code,
                detail_code,
            } => {
                self.attempts
                    .stop(&attempt, Cancelled::StreamEnded { code, detail_code });
                Ok(())
            }
            Served::Drained => match live.draining.as_mut() {
                Some(draining) => {
                    draining.drained = true;
                    Ok(())
                }
                None => Err(violated(SessionViolation::drained_unasked())),
            },
        }
    }

    /// The node holds a registration: once it holds every one the responder is ready.
    fn registered(&mut self, reg_ref: &str, reg_id: RegId) {
        let held_every_registration = self.registrations.all_confirmed();
        if let Some(index) = self.registrations.confirm(reg_ref, reg_id) {
            tracing::info!(
                group = ?self.registrations.group(index),
                %reg_id,
                "the responder is registered"
            );
            if !held_every_registration && self.registrations.all_confirmed() {
                self.registered_in_last_session = true;
                self.attempts.resend_all();
                if let Some(ready) = self.ready.take() {
                    drop(ready.send(Ok(())));
                }
            }
        } else {
            tracing::debug!(
                "the node registered `{reg_ref}`, which this responder never asked for"
            );
        }
    }

    /// A registration the node refused ends the responder, and the ones it accepted are given up, so that a
    /// responder never serves fewer ops than its program asked for.
    fn refused(
        &self,
        live: &Live,
        reg_ref: &str,
        reason: RejectReason,
        violations: Vec<String>,
    ) -> Ended {
        // The refusal is what the responder ends with, whether or not the node still reads the others' giving up.
        let _given_up = self
            .registrations
            .confirmed_ids()
            .into_iter()
            .try_for_each(|reg_id| live.link.send(frames::deregister(reg_id)));
        let error = match self.registrations.refused(reg_ref) {
            Some((contract, group)) if self.registrations.len() > 1 => {
                ServeError::OneRegistrationRefused {
                    contract,
                    group,
                    reason,
                    violations,
                }
            }
            Some(_) | None => ServeError::RegistrationRefused { reason, violations },
        };
        Ended::Failed(error)
    }

    fn invoked(&mut self, invoked: Invoked) -> Result<(), Ended> {
        let charged = charged(
            self.registrations
                .charge(Some(&invoked.reg_id), Some(&invoked.details.attempt)),
        )?;
        let attempt = invoked.details.attempt.clone();
        let started = match charged {
            Charged::To(index) => match self.registrations.handler(index, &invoked.op).cloned() {
                Some(handler) => self.attempts.start(invoked, handler),
                None => self.attempts.report_unrunnable(attempt, Failed::NoHandler),
            },
            Charged::ToNone => self
                .attempts
                .report_unrunnable(attempt, Failed::UnknownRegistration),
        };
        if let Err(error) = started {
            tracing::warn!("an invocation was ignored: {error}");
        }
        Ok(())
    }

    fn unreadable(&mut self, unreadable: UnreadableInvocation) -> Result<(), Ended> {
        let charged = charged(
            self.registrations
                .charge(unreadable.reg_id.as_ref(), unreadable.attempt.as_ref()),
        )?;
        if let Some(attempt) = unreadable.attempt {
            let failed = match (charged, unreadable.reg_id) {
                (Charged::ToNone, Some(_)) => Failed::UnknownRegistration,
                (Charged::To(_) | Charged::ToNone, _) => Failed::UnreadableInvocation,
            };
            if let Err(error) = self.attempts.report_unrunnable(attempt, failed) {
                tracing::warn!("an invocation was ignored: {error}");
            }
        } else {
            tracing::warn!("an invocation was dropped: {}", unreadable.fault);
        }
        Ok(())
    }

    fn acked(
        &mut self,
        registrations: &[(RegId, bool)],
        attempts: Vec<(ostrel_gateway_proto::identifiers::AttemptRef, AttemptStatus)>,
    ) -> Result<(), Ended> {
        if registrations
            .iter()
            .any(|(reg_id, live)| !live && self.registrations.holds(reg_id))
        {
            return Err(Ended::Broken(Broken::RegistrationLost));
        }
        for (attempt, status) in attempts {
            match status {
                AttemptStatus::Running => {}
                AttemptStatus::CancelRequested { reason } => self
                    .attempts
                    .stop(&attempt, Cancelled::Requested { reason }),
                AttemptStatus::Gone => self.attempts.gone(&attempt),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "session_test.rs"]
mod session_test;
