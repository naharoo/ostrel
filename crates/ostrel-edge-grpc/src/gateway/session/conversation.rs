//! The frames an open Session exchanges until it closes.

use std::collections::HashMap;

use ostrel_core::local_seats::LocalDelivery;
use ostrel_core::responders::{
    AttemptState, LocalBooking, RegisterError, RegisterRefused, Registered, RegistrationError,
    RegistrationRequest, Reopened, ResultAck, Unauthenticated,
};
use ostrel_core::stop_notices::StopInbox;
use ostrel_core::stream_reader::StreamItem;
use ostrel_core::stream_writer::WriteRefused;
use ostrel_core::trace_context::attempt_context;
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::Outcome;
use tokio::task::{Id as TaskId, JoinError, JoinSet};
use tonic::Status;

use crate::gateway::GatewayService;
use crate::gateway::frame_stream::{ClientFrames, FrameSink, next_frame};
use crate::gateway::session::Opened;
use crate::gateway::session::asked::{Asked, asked_of};
use crate::gateway::session::flight::{Claims, Delivery, Done, Ended, Event, Flight, Ready};
use crate::gateway::session::frames::{
    cancel_invocation, drained, go_away, heartbeat_ack, reauth_ok, register_failed, registered,
    result_ack, stream_credits, stream_end, stream_half_close, stream_item, welcome,
};
use crate::gateway::session::invocations::invocation;
use crate::gateway::session::use_cases::Session;
use crate::gateway::status::{INTERNAL_DETAIL, ProtocolViolation, refused_write};
use ostrel_core::call_use_cases::ItemDirection;

/// The reason a stream the Session itself ended is told ended for: the outcome the call ends with.
const STREAM_INTERRUPTED: &str = "STREAM_INTERRUPTED";

/// What a responder is told when its Session is no longer authenticated. Which way it failed reaches the
/// node's log alone: a refusal describes no credential.
const UNAUTHENTICATED: &str = "the session is no longer authenticated";

/// Serves one open Session: it welcomes the responder, answers what a resume re-bound, and then exchanges
/// frames until the Session closes.
pub(crate) async fn converse(
    service: &GatewayService,
    opened: Opened,
    frames: ClientFrames<wire::SessionClientFrame>,
    sink: &FrameSink<wire::SessionServerFrame>,
) {
    let Opened {
        mut session,
        sdk,
        registrations,
        gone,
        drain_ack,
        open: _counted_until_the_session_ends,
    } = opened;
    let session_id = session.instance.session_id.to_string();
    for (_reg_ref, rebound) in &registrations {
        if let Ok(registered) = rebound {
            session.seating.enrol(registered, &session.registrations);
        }
    }
    let opening = std::iter::once(welcome(
        &session.instance,
        service.node_id,
        service.responders.terms,
        sdk,
        &gone,
    ))
    .chain(
        registrations
            .iter()
            .map(|(reg_ref, rebound)| answer(reg_ref.clone(), rebound)),
    )
    .collect();
    match write(sink, opening, session).await {
        Step::Go(session) => {
            let mut flight = Flight::default();
            let session = *session;
            exchange(service, &mut flight, session, drain_ack, frames, sink).await;
            interrupt_streams_left(service, flight.streams_left()).await;
        }
        Step::Over => {}
    }
    tracing::info!(%session_id, "a session ended; no frame of it is handled any more");
}

/// A Session that is over leaves its Responder without the streams it still held: a stream is never resumed, so
/// each ends `STREAM_INTERRUPTED` for its caller at once, rather than when the lease of its attempt lapses.
async fn interrupt_streams_left(service: &GatewayService, calls: Vec<CallId>) {
    for call_id in calls {
        if let Err(error) = (service.calls.interrupt_stream)(call_id, None).await {
            tracing::warn!(%error, %call_id, "the stream of a session that is over could not be interrupted; its attempt's lease ends it");
        }
    }
}

/// What a node tells a responder about one of the registrations it asked for.
fn answer(
    reg_ref: String,
    rebound: &Result<Registered, RegisterRefused>,
) -> wire::SessionServerFrame {
    match rebound {
        Ok(registration) => registered(reg_ref, registration),
        Err(refused) => register_failed(reg_ref, refused),
    }
}

/// What one step of a Session left to do.
enum Step {
    Go(Box<Session>),
    /// The Session is over; its stream carries nothing more.
    Over,
}

impl Step {
    fn go(session: Session) -> Self {
        Self::Go(Box::new(session))
    }
}

/// Writes the frames one step of the Session produced. A responder that stopped reading its stream needs no
/// further frame, and the Session is over.
async fn write(
    sink: &FrameSink<wire::SessionServerFrame>,
    frames: Vec<wire::SessionServerFrame>,
    session: Session,
) -> Step {
    for frame in frames {
        if sink.send(frame).await.is_err() {
            return Step::Over;
        }
    }
    Step::go(session)
}

/// Books an invocation the node claimed for a registration of this Session, and starts opening it, unless the
/// registration it was claimed for was taken again and the new one has no credit for it.
fn begin_local(
    service: &GatewayService,
    session: &mut Session,
    flight: &mut Flight,
    delivery: LocalDelivery,
) {
    let LocalDelivery {
        reg_id,
        invocation,
        spent_from,
    } = delivery;
    let booked = session.registrations.delivered_locally(
        &reg_id,
        invocation.attempt_ref.clone(),
        &spent_from,
    );
    if booked == LocalBooking::Uncredited {
        tracing::warn!(
            %reg_id,
            call_id = %invocation.attempt_ref.call_id,
            "an invocation claimed for a registration that was given up and taken again has no credit of the new one; its lease ends the attempt"
        );
        return;
    }
    flight.begin_opening(service, reg_id, invocation);
}

/// Keeps the seats of the registrations this Session still holds, and none once it may claim no more.
fn keep_seats(session: &mut Session, stance: &Stance) {
    session.seating.retain_held(&session.registrations);
    if stance.draining || stance.claims() != Claims::Any {
        session.seating.withdraw_all();
    }
}

/// Ready at once for the registration that has a claim to go on with, and never otherwise.
async fn when_continuing(reg_id: Option<RegId>) -> RegId {
    match reg_id {
        Some(reg_id) => reg_id,
        None => std::future::pending().await,
    }
}

/// The wait of this Session's claim ticks, which the node tells apart from the ticks of every other Session.
fn claim_ticks(service: &GatewayService, session: &Session) -> ostrel_core::waits::Wait {
    service
        .waits
        .claim
        .for_instance(&session.instance.session_id)
}

/// What woke a Session that was waiting.
enum Woke {
    Drained,
    ClaimDue,
    Queued(RegId),
    /// The node claimed an invocation for a registration of this Session in the step of its dispatch, or, with
    /// none, every invocation it claimed was read and its slots are given back.
    Local(Option<Box<LocalDelivery>>),
    /// A registration whose last turn made as many claims as a turn may and has more to go on from.
    Continuing(RegId),
    /// A subscription the Session asked for came back, or the task that was to bring it failed and the answer
    /// is the failure.
    Reopened(Option<(RegId, Reopened)>),
    Stopped(AttemptRef),
    /// A step in flight ended, or the channels of an attempt's stream need a pass: they had activity, or their poll
    /// came due.
    Flight(Event),
    Asked(Option<Result<Box<wire::SessionClientFrame>, Status>>),
}

/// Reads the Session's frames until it closes (a responder that stopped sending is waited on until what was in
/// flight is booked and written), and runs what they ask beside each other. The conversation alone
/// holds the Session's state and writes its frames: a claim, the recording of a result and a heartbeat ask the
/// Backend as steps of their own, at most [`STEPS_IN_FLIGHT`](crate::gateway::session::flight::STEPS_IN_FLIGHT)
/// at once, and each is booked in the Session and its frames written when it ends. A call queued for one of the
/// Session's registrations, the credits a grant adds, a continuation to go on from and the claim tick make a
/// registration claim, once at a time. Once a responder sent `Drain`, the Session makes no new claim, and a claim
/// whose answer is unknown is repeated at each claim tick, whether or not its registration was given up since.
/// One that listed `drain_ack` is then sent `Drained` after every invocation the Backend claimed and every step in
/// flight; one that did not is sent no `Drained`. A Session whose access token has run out closes
/// `UNAUTHENTICATED`, which the claim cadence makes prompt even for a responder that has gone quiet.
async fn exchange(
    service: &GatewayService,
    flight: &mut Flight,
    mut session: Session,
    drain_ack: bool,
    mut frames: ClientFrames<wire::SessionClientFrame>,
    sink: &FrameSink<wire::SessionServerFrame>,
) {
    let ticks = claim_ticks(service, &session);
    let mut claim_tick = ticks.sleep(service.claim_interval);
    let mut drain = service.drain.clone();
    let mut stops = service.stops.listen();
    let mut reopens: JoinSet<(RegId, Reopened)> = JoinSet::new();
    let mut reopening: HashMap<TaskId, RegId> = HashMap::new();
    let mut stance = Stance::new();
    loop {
        stance.note_expiry(service, &session);
        keep_seats(&mut session, &stance);
        if stance.take_reopening_due() {
            ask_for_reopens(service, &mut session, &mut reopens, &mut reopening);
        }
        stance.send_away_once_streamless(flight);
        flight.start_due(service, &mut session, stance.claims());
        if stance.drained_owed
            && is_settled(&session, flight)
            && !tell_drained(&mut stance, sink).await
        {
            return;
        }
        if stance.ending.is_some() && flight.is_idle() && session.seating.is_quiet() {
            return stance.conclude(sink).await;
        }
        let continuing = continuing_of(&session, flight, stance.claims() == Claims::Any);
        let woke = tokio::select! {
            biased;
            Some(event) = flight.next_event() => Woke::Flight(event),
            delivery = session.seating.next_wake(stance.awaits_slots()) => Woke::Local(delivery.map(Box::new)),
            () = drain.drained(), if stance.ending.is_none() && stance.node == NodeState::Serving => Woke::Drained,
            reg_id = when_continuing(continuing) => Woke::Continuing(reg_id),
            () = &mut claim_tick, if stance.ending.is_none() => {
                claim_tick = ticks.sleep(service.claim_interval);
                ask_again_to_interrupt_for_gaps(service, flight).await;
                Woke::ClaimDue
            }
            reg_id = session.registrations.next_wake() => Woke::Queued(reg_id),
            Some(joined) = reopens.join_next_with_id() => Woke::Reopened(settled(&mut reopening, joined)),
            stopped = next_stop(&mut stops) => Woke::Stopped(stopped),
            frame = next_frame(&mut frames), if flight.has_room() && stance.ending.is_none() => Woke::Asked(frame.map(|read| read.map(Box::new))),
        };
        let step = match woke {
            Woke::Drained => {
                stance.node = NodeState::Draining;
                Step::go(session)
            }
            Woke::Flight(event) => flight_event(service, session, flight, event, sink).await,
            Woke::Local(Some(delivery)) => {
                begin_local(service, &mut session, flight, *delivery);
                Step::go(session)
            }
            Woke::Stopped(attempt) => stopped(service, session, attempt, flight, true, sink).await,
            Woke::ClaimDue => {
                due(
                    service,
                    &mut session,
                    flight,
                    &stance,
                    &mut reopens,
                    &mut reopening,
                );
                Step::go(session)
            }
            Woke::Local(None) | Woke::Reopened(None) => Step::go(session),
            Woke::Reopened(Some((reg_id, outcome))) => {
                let open = session.registrations.watch_reopened(&reg_id, outcome);
                flight.want_if(open && !stance.draining, reg_id);
                Step::go(session)
            }
            Woke::Queued(reg_id) | Woke::Continuing(reg_id) => {
                flight.want_if(!stance.draining, reg_id);
                Step::go(session)
            }
            Woke::Asked(None) => {
                stance.ending.get_or_insert(Ending::HalfClosed);
                Step::go(session)
            }
            Woke::Asked(Some(Err(status))) => {
                return tracing::debug!(%status, "the stream of a responder's session broke");
            }
            Woke::Asked(Some(Ok(frame))) => {
                answer_frame(
                    service,
                    *frame,
                    drain_ack,
                    &mut stance,
                    session,
                    flight,
                    sink,
                )
                .await
            }
        };
        match step {
            Step::Go(next) => session = *next,
            Step::Over => return,
        }
    }
}

/// Writes the end of every stream that ended and has nothing of it still in flight. Whether the responder still
/// reads.
async fn tell_ended_streams(
    flight: &mut Flight,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> bool {
    for (attempt, reason) in flight.take_ended_streams() {
        if let Booked::Over = written(sink, stream_end(&attempt, &reason)).await {
            return false;
        }
    }
    true
}

/// The registration that goes on from a continuation, when the Session may claim and has room for another claim.
/// Nothing once the responder drains or the Session ends: a wake that a loop cannot act on would be ready again
/// at once.
fn continuing_of(session: &Session, flight: &Flight, may_claim: bool) -> Option<RegId> {
    if !may_claim || !flight.has_room() {
        return None;
    }
    session
        .registrations
        .continuing_claims()
        .into_iter()
        .find(|reg_id| !flight.is_claiming(reg_id))
}

/// Whether the Session holds no claim whose answer is unknown, has no step in flight or waiting, and has no
/// invocation the node claimed for it still on its way: what `Drained` promises.
fn is_settled(session: &Session, flight: &Flight) -> bool {
    flight.is_idle()
        && session.registrations.unanswered_claims().is_empty()
        && session.seating.is_quiet()
}

/// What a claim tick asks: to ask for the subscriptions that are closed, and to claim for every registration, or
/// only to repeat the claims whose answer is unknown once the responder drains.
fn due(
    service: &GatewayService,
    session: &mut Session,
    flight: &mut Flight,
    stance: &Stance,
    reopens: &mut JoinSet<(RegId, Reopened)>,
    reopening: &mut HashMap<TaskId, RegId>,
) {
    if !stance.draining {
        ask_for_reopens(service, session, reopens, reopening);
    }
    flight.want_all(if stance.draining {
        session.registrations.unanswered_claims()
    } else {
        session.registrations.claim_targets()
    });
}

/// Sends the `Drained` the responder is owed. Whether the responder still reads.
async fn tell_drained(stance: &mut Stance, sink: &FrameSink<wire::SessionServerFrame>) -> bool {
    stance.drained_owed = false;
    sink.send(drained()).await.is_ok()
}

/// What the conversation knows of the responder's own words, which the frames it sends change.
struct Stance {
    draining: bool,
    drained_owed: bool,
    registered_meanwhile: bool,
    /// The node drains: the Session claims nothing more and is sent away once the streams it holds are over.
    node: NodeState,
    /// How the Session ends, once it is to: it begins no claim and reads no frame from then on, and ends when
    /// every step in flight was booked and its frames written.
    ending: Option<Ending>,
}

impl Stance {
    fn new() -> Self {
        Self {
            draining: false,
            drained_owed: false,
            registered_meanwhile: true,
            node: NodeState::Serving,
            ending: None,
        }
    }

    /// Ends the Session the way it is to end.
    async fn conclude(&mut self, sink: &FrameSink<wire::SessionServerFrame>) {
        if let Some(ending) = self.ending.take() {
            ending.conclude(sink).await;
        }
    }

    /// Whether what registered since the last turn is yet to be asked for its subscriptions, which a Session that is
    /// draining or ending does not do. Says so once.
    fn take_reopening_due(&mut self) -> bool {
        std::mem::take(&mut self.registered_meanwhile) && !self.draining && self.ending.is_none()
    }

    /// A token that ran out ends the Session once what is in flight is written.
    fn note_expiry(&mut self, service: &GatewayService, session: &Session) {
        if self.ending.is_none()
            && let Err(unauthenticated) = session.instance.token.check(service.authentication.now())
        {
            self.ending = Some(Ending::Unauthenticated(unauthenticated));
        }
    }

    /// A draining node sends a Session away as soon as it holds no stream, which its own end, or the end the node
    /// gives it after its grace, brings about.
    fn send_away_once_streamless(&mut self, flight: &Flight) {
        if self.node == NodeState::Draining && !flight.holds_a_stream() {
            self.ending.get_or_insert(Ending::GoAway);
        }
    }

    /// Whether the Session waits for the invocations the node claimed for it to be read: it owes `Drained` or ends.
    fn awaits_slots(&self) -> bool {
        self.drained_owed || self.ending.is_some()
    }

    fn claims(&self) -> Claims {
        if self.ending.is_some() {
            Claims::None
        } else if self.node == NodeState::Draining {
            Claims::Draining
        } else {
            Claims::Any
        }
    }
}

/// Whether the node this Session is served by drains.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeState {
    Serving,
    Draining,
}

/// How a Session that is ending ends.
enum Ending {
    /// The node drains: the responder is told to go elsewhere.
    GoAway,
    /// The token ran out or did not validate.
    Unauthenticated(Unauthenticated),
    /// The responder stopped sending.
    HalfClosed,
}

impl Ending {
    async fn conclude(self, sink: &FrameSink<wire::SessionServerFrame>) {
        match self {
            Self::GoAway => sink.end_with(go_away()).await,
            Self::Unauthenticated(unauthenticated) => close(sink, &unauthenticated).await,
            Self::HalfClosed => {}
        }
    }
}

/// Does what one frame of the responder asks: what must wait for a step is parked in the flight.
async fn answer_frame(
    service: &GatewayService,
    frame: wire::SessionClientFrame,
    drain_ack: bool,
    stance: &mut Stance,
    mut session: Session,
    flight: &mut Flight,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    match asked_of(frame, &*service.responders.draw_report_id) {
        Err(refusal) => {
            sink.fail(refusal.status()).await;
            Step::Over
        }
        Ok(Asked::Drain) => {
            stance.drained_owed |= drain_ack && !stance.draining;
            stance.draining = true;
            session.registrations.stop_credits();
            Step::go(session)
        }
        Ok(Asked::Register { .. }) if stance.draining => {
            sink.fail(ProtocolViolation::RegisterAfterDrain.status())
                .await;
            Step::Over
        }
        Ok(Asked::Register { reg_ref, request }) => {
            stance.registered_meanwhile = true;
            register(service, session, reg_ref, request, sink).await
        }
        Ok(Asked::Deregister(reg_id)) => {
            session.seating.give_up(&reg_id);
            let session = match settle_claim_of(service, session, flight, &reg_id, sink).await {
                Step::Go(session) => *session,
                Step::Over => return Step::Over,
            };
            flight.forget(&reg_id);
            deregister(service, session, reg_id).await
        }
        Ok(Asked::Grant { reg_id, credits }) => {
            grant(&mut session, flight, reg_id, credits);
            Step::go(session)
        }
        Ok(Asked::Heartbeat(attempts)) => {
            flight.park_heartbeat(attempts);
            Step::go(session)
        }
        Ok(Asked::Reported { attempt, result }) => {
            flight.park_report(attempt, result);
            Step::go(session)
        }
        Ok(Asked::ReAuth(token)) => reauth(service, session, token, stance, sink).await,
        Ok(Asked::StreamItem {
            attempt,
            seq,
            payload,
        }) => match flight.park_stream_item(attempt.clone(), seq, payload) {
            Ok(None) => Step::go(session),
            Ok(Some(outcome)) => {
                let span = flight.log_context(&attempt).span();
                end_stream_violating(service, span, &attempt, outcome).await;
                Step::go(session)
            }
            Err(violation) => {
                sink.fail(violation.status()).await;
                Step::Over
            }
        },
        Ok(Asked::StreamHalfClose { attempt, seq }) => {
            parked(flight.park_stream_half_close(attempt, seq), session, sink).await
        }
        Ok(Asked::StreamCredits {
            attempt,
            items,
            bytes,
        }) => {
            parked(
                flight.park_stream_credits(attempt, items, bytes),
                session,
                sink,
            )
            .await
        }
    }
}

/// Ends the call of a stream whose Responder sent an item that broke its policy. The Session and its other
/// attempts go on, and the attempt is told to stop like any other.
async fn end_stream_violating(
    service: &GatewayService,
    span: tracing::Span,
    attempt: &AttemptRef,
    outcome: Outcome,
) {
    span.in_scope(|| tracing::info!(detail = %outcome.detail, "a responder sent an item that broke the policy of its stream"));
    if let Err(error) = (service.calls.end_stream_violating)(attempt.call_id, outcome).await {
        span.in_scope(|| tracing::warn!(%error, "the stream could not be ended; its deadline or idle timeout ends it"));
    }
}

/// Goes on with the Session after a stream frame was parked, or fails it for the frame the protocol does not allow.
async fn parked(
    parked: Result<(), ProtocolViolation>,
    session: Session,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    match parked {
        Ok(()) => Step::go(session),
        Err(violation) => {
            sink.fail(violation.status()).await;
            Step::Over
        }
    }
}

/// What booking a step that ended left to do.
enum Booked {
    Go,
    /// The Session is over; its stream carries nothing more.
    Over,
}

/// Lets the claim in flight of a registration end and books it, and lets the invocations it took be opened and
/// written, before the registration is given up: the invocations it took are written first, and nothing is booked into a registration that is gone.
async fn settle_claim_of(
    service: &GatewayService,
    mut session: Session,
    flight: &mut Flight,
    reg_id: &RegId,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    while flight.is_claiming(reg_id) || flight.is_opening_for(reg_id) {
        let Some(ended) = flight.next_ended().await else {
            break;
        };
        match book(service, session, flight, ended, sink).await {
            Step::Go(next) => session = *next,
            Step::Over => return Step::Over,
        }
    }
    Step::go(session)
}

/// What the Session does when a step ended or a stream was woken.
async fn flight_event(
    service: &GatewayService,
    session: Session,
    flight: &mut Flight,
    event: Event,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    match event {
        Event::Ended(ended) => book(service, session, flight, ended, sink).await,
        Event::StreamWoke(attempt, cause) => {
            flight.note_wake(&attempt, cause);
            Step::go(session)
        }
    }
}

/// Books what a step that ended did in the Session, then writes the frames it produced, and after a claim the
/// cancels kept for the attempts it may have taken, and the end of every stream that has nothing more in flight.
async fn book(
    service: &GatewayService,
    session: Session,
    flight: &mut Flight,
    ended: Ended,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    let step = book_step(service, session, flight, ended, sink).await;
    then_tell_ended_streams(step, flight, sink).await
}

/// Goes on with the Session after the end of every stream that has nothing more in flight was written.
async fn then_tell_ended_streams(
    step: Step,
    flight: &mut Flight,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    let Step::Go(session) = step else {
        return Step::Over;
    };
    let session = *session;
    if tell_ended_streams(flight, sink).await {
        Step::go(session)
    } else {
        Step::Over
    }
}

/// Books what a step that ended did in the Session, then writes the frames it produced. A step whose task failed
/// ends the Session, and the steps still in flight are dropped with it.
async fn book_step(
    service: &GatewayService,
    mut session: Session,
    flight: &mut Flight,
    ended: Ended,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    let done = match ended {
        Ok(done) => done,
        Err(failed) => {
            tracing::error!(error = %failed, "a step of a session did not finish; the session is closed");
            sink.fail(Status::internal(INTERNAL_DETAIL)).await;
            return Step::Over;
        }
    };
    let claimed_for = match &done {
        Done::Claim(begun, _answered) => Some(begun.reg_id),
        Done::Delivery(..)
        | Done::Report(..)
        | Done::Heartbeat(..)
        | Done::StreamAppend(..)
        | Done::StreamGrant(..)
        | Done::StreamPass(..) => None,
    };
    let delivered = match &done {
        Done::Delivery(_reg_id, attempt, _delivery) => Some(attempt.clone()),
        Done::Claim(..)
        | Done::Report(..)
        | Done::Heartbeat(..)
        | Done::StreamAppend(..)
        | Done::StreamGrant(..)
        | Done::StreamPass(..) => None,
    };
    if let Booked::Over = book_done(service, &mut session, flight, done, sink).await {
        return Step::Over;
    }
    if let Some(attempt) = delivered
        && flight.take_stop_after_opening(&attempt)
    {
        return stopped(service, session, attempt, flight, false, sink).await;
    }
    match claimed_for {
        Some(reg_id) => replay_stops(service, session, &reg_id, flight, sink).await,
        None => Step::go(session),
    }
}

async fn book_done(
    service: &GatewayService,
    session: &mut Session,
    flight: &mut Flight,
    done: Done,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Booked {
    match done {
        Done::Claim(begun, answered) => {
            let reg_id = begun.reg_id;
            let booked = (service.responders.finish_claim)(session, &begun, answered);
            if !flight.is_wanted(&reg_id)
                && !session.registrations.is_continuing(&reg_id)
                && session.registrations.queue_watch_is_open(&reg_id)
            {
                let unpromised = session
                    .registrations
                    .seat_credits(&reg_id)
                    .map_or(0, |credits| credits.get());
                tracing::debug!(%reg_id, unpromised, "a registration's claim ended with nothing more wanted for it and its queue watch open");
            }
            match booked {
                Ok(invocations) => {
                    for claimed in invocations {
                        flight.begin_opening(service, reg_id, claimed);
                    }
                    Booked::Go
                }
                Err(
                    error @ (RegistrationError::UnknownRegistration(_)
                    | RegistrationError::ClaimInFlight { .. }),
                ) => {
                    tracing::debug!(reason = %error, "a claim named a registration the session does not hold");
                    Booked::Go
                }
                Err(error @ RegistrationError::Backend(_)) => {
                    tracing::warn!(reason = %error, %reg_id, "a claim of a session could not be made");
                    Booked::Go
                }
            }
        }
        Done::Delivery(reg_id, attempt, delivery) => {
            deliver(service, session, flight, reg_id, &attempt, delivery, sink).await
        }
        Done::Report(attempt, recorded) => {
            (service.responders.book_result)(session, &attempt, &recorded);
            let ack = match recorded {
                Ok(()) => {
                    flight.forget_sent(&attempt);
                    ResultAck::ACCEPTED
                }
                Err(refused) => {
                    let ack = flight.log_context(&attempt).span().in_scope(|| {
                        tracing::info!(reason = %refused, "a result a responder reported was not recorded");
                        refused.ack()
                    });
                    if !ack.retry {
                        flight.forget_sent(&attempt);
                    }
                    ack
                }
            };
            written(sink, result_ack(&attempt, ack)).await
        }
        Done::StreamAppend(attempt, counted, written) => {
            if let (Some(op), Ok(())) = (&counted, &written) {
                (service.calls.count_stream_item)(op, ItemDirection::Down);
            }
            booked_write(service, flight, written, &attempt, sink).await
        }
        Done::StreamGrant(attempt, _grants, granted) => {
            if let Err(failed) = granted {
                flight
                    .log_context(&attempt)
                    .span()
                    .in_scope(|| tracing::warn!(reason = %failed, "credits a responder granted could not be granted; the next credits carry them"));
            }
            Booked::Go
        }
        Done::StreamPass(attempt, _forward, passed) => {
            book_stream_pass(service, flight, attempt, passed, sink).await
        }
        Done::Heartbeat(begun, asked) => {
            match (service.responders.finish_heartbeat)(session, &begun, asked) {
                Ok(heartbeated) => {
                    session.seating.retain_held(&session.registrations);
                    forget_gone(flight, &heartbeated.states);
                    written(
                        sink,
                        heartbeat_ack(&heartbeated.leases, &heartbeated.states),
                    )
                    .await
                }
                Err(error) => {
                    tracing::warn!(reason = %error, "a heartbeat of a session could not be carried out");
                    Booked::Go
                }
            }
        }
    }
}

/// A channel of the attempt's stream holds a gap: the stream is told no more, and the call ends
/// `STREAM_INTERRUPTED` with the detail code `SEQ_GAP`, once.
async fn end_for_a_gap(service: &GatewayService, flight: &mut Flight, attempt: &AttemptRef) {
    if !flight.end_stream_once(attempt, STREAM_INTERRUPTED) {
        return;
    }
    ask_to_interrupt_for_a_gap(service, flight, attempt).await;
}

/// Asks the Backend to end the call of the attempt for a gap, and owes the request until it is taken: it is asked
/// again at each claim tick, so that one failed request does not leave the call to its idle timeout.
async fn ask_to_interrupt_for_a_gap(
    service: &GatewayService,
    flight: &mut Flight,
    attempt: &AttemptRef,
) {
    let asked = (service.calls.interrupt_stream)(
        attempt.call_id,
        Some(ostrel_gateway_proto::detail_code::SEQ_GAP),
    )
    .await;
    flight.set_gap_interrupt_owed(attempt, asked.is_err());
    if let Err(error) = asked {
        flight.log_context(attempt).span().in_scope(
            || tracing::warn!(%error, "the stream that holds a gap could not be interrupted; it is asked again at the next claim tick"),
        );
    }
}

async fn ask_again_to_interrupt_for_gaps(service: &GatewayService, flight: &mut Flight) {
    for attempt in flight.gap_interrupts_owed() {
        ask_to_interrupt_for_a_gap(service, flight, &attempt).await;
    }
}

/// Writes what a pass over the channels of an attempt's stream found, after ending the call for a gap.
async fn book_stream_pass(
    service: &GatewayService,
    flight: &mut Flight,
    attempt: AttemptRef,
    passed: ostrel_core::stream_forward::Passed,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Booked {
    if passed.gap {
        end_for_a_gap(service, flight, &attempt).await;
    }
    for entry in passed.entries {
        let frame = match entry {
            StreamItem::Item { seq, payload, .. } => stream_item(&attempt, seq, payload.to_vec()),
            StreamItem::End { seq } => stream_half_close(&attempt, seq),
        };
        if let Booked::Over = written(sink, frame).await {
            return Booked::Over;
        }
    }
    match passed.credits {
        Some(credits) => {
            written(sink, stream_credits(&attempt, credits.items, credits.bytes)).await
        }
        None => Booked::Go,
    }
}

/// The Session learned the attempts that are gone are over: it keeps their trace no longer.
fn forget_gone(flight: &mut Flight, states: &[(AttemptRef, AttemptState)]) {
    for (attempt, state) in states {
        if *state == AttemptState::Gone {
            flight.forget_sent(attempt);
        }
    }
}

/// A stream frame the channel took changes nothing the Responder is told. One the Backend could not store ends
/// that stream alone, `STREAM_INTERRUPTED` for its caller, and the Session and its other attempts go on; an entry
/// the channel refused is a violation of the Responder, and fails the Session with what it did.
async fn booked_write(
    service: &GatewayService,
    flight: &mut Flight,
    written: Result<(), WriteRefused>,
    attempt: &AttemptRef,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Booked {
    let Err(refused) = written else {
        return Booked::Go;
    };
    let span = flight.log_context(attempt).span();
    if let WriteRefused::Backend(_) = refused {
        span.in_scope(
            || tracing::warn!(reason = %refused, "a stream frame of a responder could not be stored; its stream is interrupted"),
        );
        flight.end_stream(attempt, STREAM_INTERRUPTED);
        if let Err(error) = (service.calls.interrupt_stream)(attempt.call_id, None).await {
            span.in_scope(
                || tracing::warn!(%error, "the stream could not be interrupted; its deadline or idle timeout ends it"),
            );
        }
        return Booked::Go;
    }
    span.in_scope(
        || tracing::info!(reason = %refused, "a stream frame of a responder was not written"),
    );
    sink.fail(refused_write(&refused)).await;
    Booked::Over
}

async fn written(
    sink: &FrameSink<wire::SessionServerFrame>,
    frame: wire::SessionServerFrame,
) -> Booked {
    if sink.send(frame).await.is_err() {
        Booked::Over
    } else {
        Booked::Go
    }
}

/// Asks the Backend, beside the Session's frames, to subscribe each registration whose queue watch is closed:
/// as soon as the registration is answered, and again at each claim tick. The answer of a subscription that
/// opened is one more wake of the loop, which then claims for the registration, so a call queued while the
/// subscription was closed is not left to the next tick.
fn ask_for_reopens(
    service: &GatewayService,
    session: &mut Session,
    reopens: &mut JoinSet<(RegId, Reopened)>,
    reopening: &mut HashMap<TaskId, RegId>,
) {
    for (ticket, channels) in session.registrations.reopen_requests() {
        let reg_id = ticket.reg_id();
        let subscribing = (service.responders.reopen)(ticket, channels);
        let task = reopens.spawn(async move { (reg_id, subscribing.await) });
        reopening.insert(task.id(), reg_id);
    }
}

/// The answer of a finished reopen task. A task that failed answers for its registration with the failure, so
/// that the registration is asked for again at the next tick instead of waiting for it for good.
fn settled(
    reopening: &mut HashMap<TaskId, RegId>,
    joined: Result<(TaskId, (RegId, Reopened)), JoinError>,
) -> Option<(RegId, Reopened)> {
    match joined {
        Ok((task, answer)) => {
            reopening.remove(&task);
            Some(answer)
        }
        Err(failed) => {
            let reg_id = reopening.remove(&failed.id())?;
            tracing::error!(%reg_id, error = %failed, "a queue watch's reopen did not finish");
            Some((reg_id, Err(failed.to_string())))
        }
    }
}

/// The attempt of the next cancel the node's listener published. It stays pending once the node publishes
/// none, which only a node that is shutting down does.
async fn next_stop(stops: &mut StopInbox) -> AttemptRef {
    match stops.next().await {
        Some(notice) => notice.attempt,
        None => std::future::pending().await,
    }
}

/// Tells the responder of an attempt this Session holds that the node stopped it, without waiting for the
/// heartbeat: a `CancelInvocation` for a stop, and the state a heartbeat is answered with for an attempt that
/// has ended. A cancel for an attempt another Session holds, or one the node could not read, sends nothing: the
/// heartbeat answers it. A cancel for an attempt the Session does not hold while a claim is in flight may be for
/// the attempt that claim took, so it is kept and told again once the claims in flight are booked.
async fn stopped(
    service: &GatewayService,
    session: Session,
    attempt: AttemptRef,
    flight: &mut Flight,
    keeping: bool,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    if flight.is_opening(&attempt) {
        flight.keep_stop_while_opening(attempt);
        return Step::go(session);
    }
    let (session, told) = (service.responders.stopped)(session, attempt.clone()).await;
    match told {
        Ok(Some((attempt, AttemptState::CancelRequested { reason }))) => {
            flight.end_stream(&attempt, &reason);
            let step = write(sink, vec![cancel_invocation(&attempt, &reason)], session).await;
            then_tell_ended_streams(step, flight, sink).await
        }
        Ok(Some(ended)) => {
            forget_gone(flight, std::slice::from_ref(&ended));
            write(sink, vec![heartbeat_ack(&[], &[ended])], session).await
        }
        Ok(None) => {
            if keeping && flight.has_a_claim_in_flight() {
                flight.keep_stop(attempt);
            }
            Step::go(session)
        }
        Err(error) => {
            tracing::warn!(reason = %error, "the cancel of an attempt could not be read; its heartbeat answers it");
            Step::go(session)
        }
    }
}

/// Tells again, once, the stops that waited for the claim of `booked` and for no other, after its invocations were
/// written. A stop told again is never kept again: the attempt can only come from a claim that was in flight when
/// the stop arrived.
async fn replay_stops(
    service: &GatewayService,
    mut session: Session,
    booked: &RegId,
    flight: &mut Flight,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    for attempt in flight.stops_due_after(booked) {
        match stopped(service, session, attempt, flight, false, sink).await {
            Step::Go(next) => session = *next,
            Step::Over => return Step::Over,
        }
    }
    Step::go(session)
}

/// Registers the Session for the ops of one contract. A node that could not write the registration answers
/// neither of the two frames a register has, so it closes the Session and the responder resumes elsewhere.
async fn register(
    service: &GatewayService,
    session: Session,
    reg_ref: String,
    request: RegistrationRequest,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    let (mut session, registration) = (service.responders.register)(session, request).await;
    let answered = match registration {
        Ok(registration) => {
            session.seating.enrol(&registration, &session.registrations);
            Ok(registration)
        }
        Err(RegisterError::Refused(refused)) => Err(refused),
        Err(error @ (RegisterError::Backend(_) | RegisterError::LeaseUnrepresentable)) => {
            tracing::warn!(reason = %error, "a registration of a session could not be written");
            sink.fail(Status::internal(INTERNAL_DETAIL)).await;
            return Step::Over;
        }
    };
    write(sink, vec![answer(reg_ref, &answered)], session).await
}

/// Removes a registration. The protocol answers a deregister with no frame, so a registration the Session
/// no longer holds and a Backend this node could not reach are logged and nothing else.
async fn deregister(service: &GatewayService, session: Session, reg_id: RegId) -> Step {
    let (session, removed) = (service.responders.deregister)(session, reg_id).await;
    if let Err(error) = removed {
        tracing::debug!(reason = %error, %reg_id, "a registration a session gave up was not removed");
    }
    Step::go(session)
}

/// Adds the credits a responder granted, and has the registration claim what they allow. A grant for a
/// registration the Session no longer holds is logged: a lease the Backend lost releases it under a responder
/// that has not yet read its `HeartbeatAck`.
fn grant(session: &mut Session, flight: &mut Flight, reg_id: RegId, credits: u32) {
    if session.registrations.credits_stopped() {
        tracing::debug!(%reg_id, credits, "a responder that drains granted credits, which a draining session takes none of");
        return;
    }
    match session.registrations.grant_more(&reg_id, credits) {
        Ok(granted) if granted.refused > 0 => {
            tracing::debug!(
                %reg_id,
                refused = granted.refused,
                "a responder granted more credits than its capacity leaves free"
            );
        }
        Ok(_within_capacity) => {}
        Err(unknown) => {
            tracing::debug!(reason = %unknown, "credits were granted to a registration the session does not hold");
            return;
        }
    }
    flight.want(reg_id);
}

/// An attempt the node claimed and could not deliver is over for the Session: its Responder never heard of it
/// and so never grants its credit back, which the node returns, and the registration claims again.
fn given_back(session: &mut Session, flight: &mut Flight, reg_id: RegId, attempt: &AttemptRef) {
    if session.registrations.ended(attempt) {
        grant(session, flight, reg_id, 1);
    }
}

/// Writes the invocation the node opened for one attempt its registration's credits claimed. An invocation of a
/// call whose own data or whose streams this node cannot read is not delivered; its attempt ends with its lease
/// in the Backend, and the Session gives its credit back.
async fn deliver(
    service: &GatewayService,
    session: &mut Session,
    flight: &mut Flight,
    reg_id: RegId,
    attempt: &AttemptRef,
    delivery: Delivery,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Booked {
    let ready = match delivery {
        Delivery::Ready(ready) => ready,
        Delivery::Unopened(undeliverable) => {
            tracing::warn!(
                reason = %undeliverable,
                call_id = %attempt.call_id,
                "an invocation whose payloads this node cannot open was not delivered"
            );
            given_back(session, flight, reg_id, attempt);
            return Booked::Go;
        }
        Delivery::Unread(unreadable) => {
            tracing::warn!(
                reason = %unreadable,
                call_id = %attempt.call_id,
                "an invocation whose streams this node cannot read was not delivered"
            );
            given_back(session, flight, reg_id, attempt);
            return Booked::Go;
        }
    };
    let Ready {
        claimed,
        types,
        stream,
        start,
    } = *ready;
    let mut sent = false;
    let written = sink
        .send_with(|| {
            let time_left = (service.responders.time_left)(&claimed);
            match invocation(&claimed, reg_id, &types, stream.as_ref(), time_left) {
                Ok(frame) => {
                    sent = true;
                    Some(frame)
                }
                Err(unreadable) => {
                    tracing::warn!(
                        reason = %unreadable,
                        call_id = %claimed.attempt_ref.call_id,
                        "an invocation this node cannot read was not delivered"
                    );
                    None
                }
            }
        })
        .await;
    if written.is_err() {
        return Booked::Over;
    }
    if sent {
        flight.keep_sent(
            claimed.attempt_ref.clone(),
            attempt_context(&claimed.trace, claimed.attempt_span_id),
        );
    }
    if !sent {
        given_back(session, flight, reg_id, &claimed.attempt_ref);
    }
    if sent && let Some(start) = start {
        flight.open_stream(claimed.attempt_ref.clone(), claimed.exchange_pattern, start);
    }
    Booked::Go
}

/// Renews the Session's access token. The attempts it claimed keep their leases whichever way this ends, so
/// their handlers run on and their results reach another Session.
async fn reauth(
    service: &GatewayService,
    mut session: Session,
    token: String,
    stance: &mut Stance,
    sink: &FrameSink<wire::SessionServerFrame>,
) -> Step {
    let renewed = (service.responders.renew_token)(session.instance.token.clone(), token).await;
    match renewed {
        Ok(renewed) => {
            session.instance.token = renewed;
            let answered = reauth_ok(session.instance.token.expires_at());
            write(sink, vec![answered], session).await
        }
        Err(unauthenticated) => {
            stance.ending = Some(Ending::Unauthenticated(unauthenticated));
            Step::go(session)
        }
    }
}

async fn close(sink: &FrameSink<wire::SessionServerFrame>, unauthenticated: &Unauthenticated) {
    tracing::info!(reason = %unauthenticated, "a session is no longer authenticated");
    sink.fail(Status::unauthenticated(UNAUTHENTICATED)).await;
}

#[cfg(test)]
#[path = "conversation_test.rs"]
mod conversation_test;
