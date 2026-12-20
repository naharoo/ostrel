//! The attempts a responder is running or still owes the node a result for: their handlers, the signals that
//! stop them, the results waiting to be delivered and the progress waiting to be sent.
//!
//! An attempt stays here until the node says it is over, which is later than the handler returning: the
//! node keeps its lease alive through the heartbeats that list it, and an attempt whose result nobody accepted
//! is delivered again.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::AttemptRef;
use tokio::sync::{Notify, watch};
use tokio::task::{AbortHandle, Id, JoinSet};

use crate::propagation::{handling, in_handling};
use crate::responder::ctx::{Cancelled, Ctx, Progress, ProgressSlot};
use crate::responder::frames::Invoked;
use crate::responder::handlers::{Handled, Handler, HandlerFuture, Start};
use crate::responder::reported::{Failed, Reported};
use crate::responder::stream::{Outbound, Port, RawIncoming, RawSender, StreamKind};
use crate::time::{Moment, Time, waits};

/// The shortest time between two progress reports of one attempt.
const PROGRESS_GAP: Duration = Duration::from_secs(1);

type Stop = Arc<watch::Sender<Option<Cancelled>>>;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AttemptsError {
    #[error(
        "the attempt {}/{}/{} is already running",
        attempt.call_id, attempt.branch, attempt.attempt
    )]
    AlreadyRunning { attempt: AttemptRef },
}

/// What a node answered a result with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ack {
    pub(crate) accepted: bool,
    pub(crate) retry: bool,
}

/// What an acknowledgement did to the attempt it was about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Acknowledged {
    Accepted,
    Refused,
    SendAgain,
    /// The attempt is none whose result was sent, so nothing changed.
    Unknown,
}

#[derive(Debug)]
enum Delivery {
    /// To be sent at the next opportunity.
    Due,
    /// Sent, and not acknowledged yet.
    Awaiting,
    /// The node asked for it again: it is sent again when its backoff ends, which the heartbeat does not
    /// shorten.
    Retry { due: Moment },
}

#[derive(Debug)]
enum State {
    Running,
    /// The handler returned its cancellation after a deadline only this runtime noticed. The node has not
    /// asked the attempt to stop, so an ack would end the call as an unrequested cancel: the attempt stays
    /// in flight, its lease kept alive by the heartbeats, until the node asks it to stop or says it is gone.
    Held,
    Reported {
        reported: Reported,
        delivery: Delivery,
    },
}

struct Attempt {
    stop: Stop,
    progress: Arc<ProgressSlot>,
    last_progress_sent: Option<Moment>,
    task: Option<AbortHandle>,
    state: State,
    /// Whether the node asked the attempt to stop, which the handler's stop reason may not say when this
    /// runtime's deadline came first.
    cancel_asked: bool,
    /// The channels of a streaming attempt.
    port: Option<Arc<Port>>,
    /// How many times the node asked for the result again since it was first sent, or since the Session began.
    resends: u32,
}

pub(crate) struct Attempts {
    running: HashMap<AttemptRef, Attempt>,
    tasks: JoinSet<Handled>,
    by_task: HashMap<Id, AttemptRef>,
    progress_wake: Arc<Notify>,
    time: Time,
    /// The longest a result the node asked for again waits to be sent.
    resend_cap: Duration,
}

fn stop_with(stop: &watch::Sender<Option<Cancelled>>, why: Cancelled) {
    stop.send_if_modified(|current| {
        if current.is_some() {
            return false;
        }
        *current = Some(why);
        true
    });
}

/// Runs the handler, and tells it its deadline passed when the time its node said the attempt had left has
/// passed on this runtime's monotonic clock. Without a time left the handler is left to the node's stop
/// notice. A handler is never stopped by force for its deadline: the node ends the call, and the handler
/// decides how to wind down.
/// Why the span of a handler that answered is an error, if it is one.
fn failure_of(handled: &Handled) -> Option<&'static str> {
    match handled {
        Handled::Response(_) => None,
        Handled::Declared(_) => Some("the handler answered with a declared error"),
        Handled::Undeclared { .. } => {
            Some("the handler failed with an error the op does not declare")
        }
        Handled::Cancelled => Some("the handler stopped because its call was cancelled"),
    }
}

async fn run_until_deadline(
    mut running: HandlerFuture,
    stop: Stop,
    left: Option<Duration>,
    time: Time,
) -> Handled {
    let Some(left) = left else {
        return running.await;
    };
    if left.is_zero() {
        stop_with(&stop, Cancelled::DeadlinePassed);
        return running.await;
    }
    tokio::select! {
        biased;
        handled = &mut running => handled,
        () = time.sleep(waits::HANDLER_DEADLINE, left) => {
            stop_with(&stop, Cancelled::DeadlinePassed);
            running.await
        }
    }
}

impl Attempts {
    pub(crate) fn new(time: Time) -> Self {
        Self {
            running: HashMap::new(),
            tasks: JoinSet::new(),
            by_task: HashMap::new(),
            progress_wake: Arc::new(Notify::new()),
            time,
            resend_cap: Duration::from_secs(10),
        }
    }

    /// What wakes the session when an attempt has progress to send.
    pub(crate) fn progress_wake(&self) -> Arc<Notify> {
        Arc::clone(&self.progress_wake)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.running.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.running.is_empty()
    }

    fn entry(&self, task: Option<AbortHandle>, state: State) -> Attempt {
        let (stop, _stopped) = watch::channel(None);
        Attempt {
            stop: Arc::new(stop),
            progress: Arc::new(ProgressSlot::new(Arc::clone(&self.progress_wake))),
            last_progress_sent: None,
            task,
            state,
            cancel_asked: false,
            port: None,
            resends: 0,
        }
    }

    /// Starts the handler of an invocation, unless the responder already holds that attempt, running or not
    /// yet acknowledged: that is `AlreadyRunning`.
    pub(crate) fn start(
        &mut self,
        invoked: Invoked,
        handler: Handler,
    ) -> Result<(), AttemptsError> {
        let Invoked {
            reg_id: _,
            op,
            payload,
            details,
            time_left,
            stream,
            trace,
        } = invoked;
        let attempt = details.attempt.clone();
        if self.running.contains_key(&attempt) {
            return Err(AttemptsError::AlreadyRunning { attempt });
        }
        if stream.map(|stream| stream.kind) != handler.stream_kind() {
            return self.report_unrunnable(attempt, Failed::WrongPattern);
        }
        let mut entry = self.entry(None, State::Running);
        let start = match stream {
            None => Start::Unary(payload),
            Some(stream) => {
                let (request, first_item) = match stream.kind {
                    StreamKind::RequestStream => (payload, None),
                    StreamKind::StreamRequest | StreamKind::Channel => {
                        (Vec::new(), stream.first_item_carried.then_some(payload))
                    }
                };
                let port = Port::open(
                    stream,
                    first_item,
                    entry.stop.subscribe(),
                    Arc::clone(&self.progress_wake),
                );
                entry.port = Some(Arc::clone(&port));
                Start::Stream {
                    request,
                    incoming: RawIncoming::of(Arc::clone(&port)),
                    sender: RawSender::of(port),
                }
            }
        };
        let ctx = Ctx::of(details, entry.stop.subscribe(), Arc::clone(&entry.progress));
        let handling = handling(&op, attempt.call_id, trace.as_ref());
        let task = self.tasks.spawn(run_until_deadline(
            Box::pin(in_handling(
                handling,
                move || handler.call(ctx, start),
                failure_of,
            )),
            Arc::clone(&entry.stop),
            time_left,
            self.time.clone(),
        ));
        entry.task = Some(task.clone());
        self.by_task.insert(task.id(), attempt.clone());
        self.running.insert(attempt, entry);
        Ok(())
    }

    /// The channels of an attempt, or none, with a log, for an attempt nobody runs or one that has no stream.
    fn port_of(&self, attempt: &AttemptRef) -> Option<&Arc<Port>> {
        let port = self
            .running
            .get(attempt)
            .and_then(|entry| entry.port.as_ref());
        if port.is_none() {
            tracing::debug!(
                call_id = %attempt.call_id,
                "a frame of a stream came for an attempt that has no stream"
            );
        }
        port
    }

    /// An item the caller sent for an attempt.
    pub(crate) fn stream_item(&mut self, attempt: &AttemptRef, seq: u64, payload: Vec<u8>) {
        if let Some(port) = self.port_of(attempt) {
            port.item(seq, payload);
        }
    }

    /// What the caller granted for the items of an attempt.
    pub(crate) fn stream_credits(&mut self, attempt: &AttemptRef, items: u32, bytes: u64) {
        if let Some(port) = self.port_of(attempt) {
            port.credits(items, bytes);
        }
    }

    /// The caller of an attempt sent nothing more.
    pub(crate) fn stream_half_close(&mut self, attempt: &AttemptRef, seq: u64) {
        if let Some(port) = self.port_of(attempt) {
            port.half_close(seq);
        }
    }

    /// The streaming attempts, in a stable order.
    fn ports(&self) -> Vec<(&AttemptRef, &Arc<Port>)> {
        let mut ports: Vec<_> = self
            .running
            .iter()
            .filter_map(|(attempt, entry)| entry.port.as_ref().map(|port| (attempt, port)))
            .collect();
        ports.sort_by_key(|(attempt, _)| order(attempt));
        ports
    }

    /// At most `room` stream frames the attempts owe the node, each attempt's in the order they are due.
    pub(crate) fn take_stream_frames(&mut self, room: usize) -> Vec<(AttemptRef, Outbound)> {
        let mut due = Vec::new();
        for (attempt, port) in self.ports() {
            let left = room.saturating_sub(due.len());
            if left == 0 {
                break;
            }
            due.extend(
                port.take_outbound(left)
                    .into_iter()
                    .map(|frame| (attempt.clone(), frame)),
            );
        }
        due
    }

    /// Whether stream frames wait to be written.
    pub(crate) fn has_stream_backlog(&self) -> bool {
        self.ports().iter().any(|(_, port)| port.has_outbound())
    }

    /// The Session that carried the streams is lost: their handlers are stopped, their channels closed and
    /// their attempts forgotten, so that none is resumed or heard of again.
    pub(crate) fn abort_streams(&mut self) {
        let streams: Vec<AttemptRef> = self
            .running
            .iter()
            .filter(|(_, entry)| entry.port.is_some())
            .map(|(attempt, _)| attempt.clone())
            .collect();
        for attempt in streams {
            let Some(entry) = self.running.remove(&attempt) else {
                continue;
            };
            stop_with(&entry.stop, Cancelled::SessionLost);
            if let Some(task) = entry.task {
                self.by_task.remove(&task.id());
            }
        }
    }

    /// Records an attempt no handler can run, as the failure it is, to be reported like any other result.
    pub(crate) fn report_unrunnable(
        &mut self,
        attempt: AttemptRef,
        failed: Failed,
    ) -> Result<(), AttemptsError> {
        if self.running.contains_key(&attempt) {
            return Err(AttemptsError::AlreadyRunning { attempt });
        }
        let entry = self.entry(
            None,
            State::Reported {
                reported: Reported::Failed(failed),
                delivery: Delivery::Due,
            },
        );
        self.running.insert(attempt, entry);
        Ok(())
    }

    /// Waits until a handler finishes and records its result, which is then due. An attempt the node already
    /// forgot is not reported: its handler finished into nothing.
    pub(crate) async fn finish_next(&mut self) -> Option<AttemptRef> {
        loop {
            let Some(joined) = self.tasks.join_next_with_id().await else {
                return std::future::pending().await;
            };
            if let Some(attempt) = self.finished(joined) {
                return Some(attempt);
            }
        }
    }

    fn finished(
        &mut self,
        joined: Result<(Id, Handled), tokio::task::JoinError>,
    ) -> Option<AttemptRef> {
        let (id, outcome) = match joined {
            Ok((id, handled)) => (id, Ok(handled)),
            Err(error) => (error.id(), Err(error)),
        };
        let attempt = self.by_task.remove(&id)?;
        let reported = match outcome {
            Ok(handled) => {
                if let Handled::Undeclared { description } = &handled {
                    tracing::error!(
                        call_id = %attempt.call_id,
                        "a handler failed with an error the op does not declare: {description}"
                    );
                }
                Reported::of(handled)
            }
            Err(error) => match error.try_into_panic() {
                Ok(payload) => {
                    tracing::error!(
                        call_id = %attempt.call_id,
                        "a handler panicked: {}",
                        panic_message(payload.as_ref())
                    );
                    Reported::Failed(Failed::Panicked)
                }
                Err(_aborted) => return None,
            },
        };
        let entry = self
            .running
            .get_mut(&attempt)
            .filter(|entry| matches!(entry.state, State::Running))?;
        if matches!(reported, Reported::Cancelled)
            && !entry.cancel_asked
            && matches!(*entry.stop.borrow(), Some(Cancelled::DeadlinePassed))
        {
            entry.state = State::Held;
            return None;
        }
        entry.state = State::Reported {
            reported,
            delivery: Delivery::Due,
        };
        Some(attempt)
    }

    /// The results to send now, each of which then waits for its acknowledgement.
    pub(crate) fn due_results(&mut self) -> Vec<(AttemptRef, Reported)> {
        let mut due = Vec::new();
        for (attempt, entry) in &mut self.running {
            if entry.port.as_ref().is_some_and(|port| port.has_outbound()) {
                continue;
            }
            if let State::Reported {
                reported,
                delivery: delivery @ Delivery::Due,
            } = &mut entry.state
            {
                *delivery = Delivery::Awaiting;
                due.push((attempt.clone(), reported.clone()));
            }
        }
        due.sort_by_key(|(attempt, _)| order(attempt));
        due
    }

    pub(crate) fn acknowledged(&mut self, attempt: &AttemptRef, ack: Ack) -> Acknowledged {
        let Some(Attempt {
            state: State::Reported { delivery, .. },
            resends,
            ..
        }) = self.running.get_mut(attempt)
        else {
            return Acknowledged::Unknown;
        };
        if !ack.accepted && ack.retry {
            let wait = resend_backoff(*resends, self.resend_cap);
            let now = self.time.now();
            *delivery = Delivery::Retry {
                due: now.checked_add(wait).unwrap_or(now),
            };
            *resends = resends.saturating_add(1);
            return Acknowledged::SendAgain;
        }
        self.running.remove(attempt);
        if ack.accepted {
            Acknowledged::Accepted
        } else {
            Acknowledged::Refused
        }
    }

    /// Keeps the backoff of a result the node asks for again within `cap`, which is the interval of the Session's
    /// heartbeat.
    pub(crate) fn resend_within(&mut self, cap: Duration) {
        self.resend_cap = cap;
    }

    /// When the earliest result the node asked for again is due.
    pub(crate) fn next_retry_due(&self) -> Option<Moment> {
        self.running
            .values()
            .filter_map(|entry| match &entry.state {
                State::Reported {
                    delivery: Delivery::Retry { due },
                    ..
                } => Some(*due),
                State::Running | State::Held | State::Reported { .. } => None,
            })
            .min()
    }

    /// Makes due the results the node asked for again whose backoff has passed at `now`.
    pub(crate) fn retry_due(&mut self, now: Moment) {
        for entry in self.running.values_mut() {
            if let State::Reported {
                delivery: delivery @ Delivery::Retry { .. },
                ..
            } = &mut entry.state
                && matches!(delivery, Delivery::Retry { due } if *due <= now)
            {
                *delivery = Delivery::Due;
            }
        }
    }

    /// Makes due every result the node did not accept yet, for a node that never saw them.
    pub(crate) fn resend_all(&mut self) {
        for entry in self.running.values_mut() {
            if let State::Reported { delivery, .. } = &mut entry.state {
                *delivery = Delivery::Due;
                entry.resends = 0;
            }
        }
    }

    /// Tells the handler of an attempt why it is being stopped. The first reason is the one it keeps, but a
    /// cancel the node asked for is remembered whichever came first, and releases a cancellation the handler
    /// already returned and the attempt held.
    pub(crate) fn stop(&mut self, attempt: &AttemptRef, why: Cancelled) {
        let Some(entry) = self.running.get_mut(attempt) else {
            return;
        };
        if matches!(
            why,
            Cancelled::Requested { .. } | Cancelled::StreamEnded { .. }
        ) {
            entry.cancel_asked = true;
            if matches!(entry.state, State::Held) {
                entry.state = State::Reported {
                    reported: Reported::Cancelled,
                    delivery: Delivery::Due,
                };
            }
        }
        stop_with(&entry.stop, why);
    }

    /// The node holds the attempt no more: its handler is told, its result is never sent and its credit is
    /// free at once, whether or not the handler has stopped.
    pub(crate) fn gone(&mut self, attempt: &AttemptRef) {
        let Some(entry) = self.running.remove(attempt) else {
            return;
        };
        stop_with(&entry.stop, Cancelled::Gone);
        if let Some(task) = entry.task {
            self.by_task.remove(&task.id());
        }
    }

    /// The attempts the node should hear the responder still holds, in a stable order.
    pub(crate) fn in_flight(&self) -> Vec<AttemptRef> {
        let mut attempts: Vec<AttemptRef> = self.running.keys().cloned().collect();
        attempts.sort_by_key(order);
        attempts
    }

    /// The drain timeout passed for the attempts `owned` selects: every handler of theirs still running is
    /// stopped for good and its attempt reported as failed.
    pub(crate) fn stop_for_drain(&mut self, owned: impl Fn(&AttemptRef) -> bool) {
        while let Some(joined) = self.tasks.try_join_next_with_id() {
            self.finished(joined);
        }
        for (attempt, entry) in &mut self.running {
            if matches!(entry.state, State::Running | State::Held) && owned(attempt) {
                stop_with(&entry.stop, Cancelled::DrainTimeout);
                entry.state = State::Reported {
                    reported: Reported::Failed(Failed::DrainTimeout),
                    delivery: Delivery::Due,
                };
                entry.task.iter().for_each(AbortHandle::abort);
            }
        }
    }

    /// The progress to send now: at most one report per attempt, and only when the attempt's last was sent
    /// `PROGRESS_GAP` ago.
    pub(crate) fn due_progress(&mut self, now: Moment) -> Vec<(AttemptRef, Progress)> {
        let mut due = Vec::new();
        for (attempt, entry) in &mut self.running {
            let allowed = entry
                .last_progress_sent
                .is_none_or(|sent| now.saturating_duration_since(sent) >= PROGRESS_GAP);
            if matches!(entry.state, State::Running)
                && allowed
                && let Some(progress) = entry.progress.take()
            {
                entry.last_progress_sent = Some(now);
                due.push((attempt.clone(), progress));
            }
        }
        due.sort_by_key(|(attempt, _)| order(attempt));
        due
    }

    /// When the earliest report that is waiting may be sent.
    pub(crate) fn next_progress_due(&self, now: Moment) -> Option<Moment> {
        self.running
            .values()
            .filter(|entry| matches!(entry.state, State::Running) && entry.progress.is_waiting())
            .map(|entry| {
                entry
                    .last_progress_sent
                    .map_or(now, |sent| sent + PROGRESS_GAP)
            })
            .min()
    }
}

/// The shortest a result the node asked for again waits.
const RESEND_FLOOR: Duration = Duration::from_millis(100);

/// How long a result the node has asked for again `resends` times waits to be sent again: the floor, doubled each
/// time, never longer than `cap`, the interval of the Session's heartbeat.
fn resend_backoff(resends: u32, cap: Duration) -> Duration {
    RESEND_FLOOR
        .saturating_mul(2_u32.saturating_pow(resends.min(20)))
        .min(cap)
}

/// The order attempts are listed in, so a frame never depends on a hash.
fn order(attempt: &AttemptRef) -> (String, String, u32) {
    (
        attempt.call_id.to_string(),
        attempt.branch.to_string(),
        attempt.attempt.get(),
    )
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a panic with no message")
}

#[cfg(test)]
#[path = "attempts_test.rs"]
mod attempts_test;
