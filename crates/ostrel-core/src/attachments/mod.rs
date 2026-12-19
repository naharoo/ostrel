//! The parties waiting on a call and what each of them finally gets.
//!
//! An attachment is node-local: the Backend holds no record of one, so the node that holds it reads the call
//! until it has an answer, and letting it go — a Detach, a closed stream, a node that died — leaves the call
//! untouched. A notification of the call's own channel wakes a waiting node early; the reads are what make it
//! converge without one.

pub mod attachment;
mod branches;
mod call_watch;
pub mod lookup;
mod progress_feed;
mod waiting;

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::Backend;
use ostrel_backend::types::CallRecord;
use ostrel_config::{HousekeepingConfig, ListenerConfig};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::Outcome;
use ostrel_values::Ts;

pub use self::attachment::{Attachment, attachment_deadline, gave_up};
pub use self::branches::{Polled, Reported};
pub use self::call_watch::{CallWatch, Woken};
pub(crate) use self::lookup::result_expired_outcome;
pub use self::lookup::{
    CallLookup, CallRefused, CallState, CancelAnswer, Finished, InProgress, Standing, TtlError,
    UNKNOWN_CALL,
};
use self::lookup::{Found, Reads};
pub use self::progress_feed::{Offer, PROGRESS_WINDOW, ProgressFeed};
use self::waiting::{Step, step};
use crate::admission::caller::Caller;
use crate::backend_read::read_once_more;
use crate::call_authz::{CallAuthz, NotAuthorized, log_refusal};
use crate::call_deadline::{DeadlineReached, reach_deadline};
use crate::call_log::LogTrace;
use crate::local_call_wakes::LocalCallWakes;
use crate::node_clock::{NodeClock, wait_on};
use crate::payload_seal::PayloadSeal;
use crate::sealed_result::{
    Opening, ResultHome, open_branch, open_outcome, open_response, unreadable,
};
use crate::span_id_draw::SpanIdDraw;
use crate::spans::AdmitSpans;
/// What a watch is built from, for a node whose events do not come from a Backend.
pub use ostrel_backend::types::{
    CallState as BackendCallState, Event as BackendEvent, EventStream,
    StreamDirection as BackendStreamDirection, StreamRef as BackendStreamRef,
};

/// What a party that asked to wait on a call got.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "one value per attach of one call, which an outcome is the size of"
)]
pub enum Attached {
    /// The call had already finished: its outcome, with the response it kept.
    Finished(Finished),
    /// The call is still in progress; the attachment waits for its outcome until its own deadline.
    Waiting(Attachment),
}

/// What one read of an attachment's call produced.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "one value per read of one call, which an outcome is the size of"
)]
pub enum Waiting {
    /// The attachment has its answer and stops waiting.
    Answered(Finished),
    /// Nothing yet; the call is read again after the duration, or as soon as it changes.
    Poll { after: Duration },
}

/// What one read of an attachment's call found.
struct Read {
    step: Step,
    /// The latest report of the record, only while the call goes on undecided.
    progress: Option<Reported>,
    home: ResultHome,
}

/// The attachments of one node: it reads calls for the parties waiting on them, and makes the transition a
/// call's own deadline calls for rather than leaving every end to a reaper.
pub struct Attachments<'a> {
    backend: &'a dyn Backend,
    clock: &'a NodeClock,
    authz: CallAuthz<'a>,
    poll_interval: Duration,
    spans: Option<(AdmitSpans, SpanIdDraw<'a>)>,
    seal: Arc<PayloadSeal>,
    local_wakes: Option<Arc<LocalCallWakes>>,
}

impl<'a> Attachments<'a> {
    pub fn new(
        backend: &'a dyn Backend,
        clock: &'a NodeClock,
        authz: CallAuthz<'a>,
        housekeeping: &HousekeepingConfig,
    ) -> Self {
        Self {
            backend,
            clock,
            authz,
            poll_interval: housekeeping.poll_interval.as_duration(),
            spans: None,
            seal: Arc::new(PayloadSeal::disabled()),
            local_wakes: None,
        }
    }

    /// The watches of this node's attachments also resolve when the node completes their call itself.
    #[must_use]
    pub fn waking_locally(mut self, wakes: Arc<LocalCallWakes>) -> Self {
        self.local_wakes = Some(wakes);
        self
    }

    /// The results a call kept are opened by `seal` where a party is answered with them.
    #[must_use]
    pub fn opening_by(mut self, seal: Arc<PayloadSeal>) -> Self {
        self.seal = seal;
        self
    }

    /// A re-attach by call id is described to `spans` as an admission of its own that links to the call it
    /// joined, with the ids `span_ids` draws.
    #[must_use]
    pub fn describing_attaches_by(mut self, spans: AdmitSpans, span_ids: SpanIdDraw<'a>) -> Self {
        self.spans = Some((spans, span_ids));
        self
    }

    /// A watch of the call, to open before the first read of it: it resolves each time the Backend announces a
    /// change of the call, so the party reads it at once instead of at its next poll.
    pub async fn watch(&self, call_id: CallId) -> CallWatch {
        let local = self
            .local_wakes
            .as_ref()
            .map(|wakes| wakes.watching(call_id));
        let watch = CallWatch::open(self.backend, self.clock.local(), call_id).await;
        match local {
            Some(local) => watch.with_local(local),
            None => watch,
        }
    }

    /// Attaches a party to the call: it gets the outcome at once if the call has finished, else an attachment
    /// with a deadline of its own, `timeout` tightened to the call's own. A party that names the op it expects
    /// is refused, once the attach rule admits it, a call of any other op: nothing of the call is read beyond
    /// its record, so no result of another op reaches it. The trace and span of the call the record keeps come
    /// with the answer, so the lines written for the party are written in them.
    pub async fn attach(
        &self,
        party: &Caller,
        call_id: CallId,
        timeout: Option<Duration>,
        expected_op: Option<&OpId>,
        listener: &ListenerConfig,
    ) -> Result<(Attached, Option<LogTrace>), CallRefused> {
        let began = self.spans.as_ref().map(|_spans| self.clock.backend_now());
        let record = self
            .record_for(party, call_id, listener, Reads::Attachment)
            .await?;
        if let Some(expected) = expected_op {
            lookup::ensure_op(call_id, &record, expected)?;
        }
        let attached = match self.described(call_id, &record).await? {
            (CallLookup::Finished { finished, .. }, _) => Attached::Finished(finished),
            (CallLookup::InProgress { progress, .. }, broadcast) => {
                let now = self.backend_now(call_id)?;
                let deadline = attachment_deadline(now, timeout, progress.timeout)
                    .map_err(|error| CallRefused::Deadline { call_id, error })?;
                if broadcast {
                    Attached::Waiting(Attachment::of_broadcast(call_id, deadline))
                } else {
                    Attached::Waiting(Attachment::new(call_id, deadline))
                }
            }
        };
        if let (Some((spans, draw)), Some(began)) = (&self.spans, began) {
            match (began, self.clock.backend_now()) {
                (Ok(start), Ok(finished)) => {
                    spans.reattached(draw, party, &record, (start, finished));
                }
                (Err(error), _) | (_, Err(error)) => {
                    tracing::warn!(%error, %call_id, "a re-attach is not described: Backend time is out of range");
                }
            }
        }
        Ok((attached, LogTrace::of_record(&record)))
    }

    /// The call as a status read finds it, with the result a finished one kept, for a party the attach rule
    /// allows.
    pub async fn look_up(
        &self,
        party: &Caller,
        call_id: CallId,
        listener: &ListenerConfig,
    ) -> Result<CallLookup, CallRefused> {
        Ok(self.look_up_of_kind(party, call_id, listener).await?.0)
    }

    /// The answer to a cancel the op's `authz.cancel` allowed the party to make. The attach rule is the only
    /// one that lets a party read a call, so a party it admits is answered with the call's status, and one it
    /// refuses with the call's state alone: nothing its own cancel could not tell it, and no read of the
    /// result. The listener still decides first which calls it shows: one it hides, and an unknown call, are
    /// not found.
    pub async fn look_up_after_cancel(
        &self,
        party: &Caller,
        call_id: CallId,
        listener: &ListenerConfig,
    ) -> Result<CancelAnswer, CallRefused> {
        let record = self.record_seen_on(call_id, listener).await?;
        match self.authz.authorize_attach(party, call_id, &record) {
            Ok(()) => Ok(CancelAnswer::Status(
                self.described(call_id, &record).await?.0,
            )),
            Err(not_authorized) => {
                log_refusal(&not_authorized);
                let found = Found::of_record(call_id, Some(&record))?;
                Ok(CancelAnswer::Standing(Standing::of(&found)))
            }
        }
    }

    /// [`Self::look_up`], with whether the call is a Broadcast, which the record it read already says.
    async fn look_up_of_kind(
        &self,
        party: &Caller,
        call_id: CallId,
        listener: &ListenerConfig,
    ) -> Result<(CallLookup, bool), CallRefused> {
        let record = self
            .record_for(party, call_id, listener, Reads::Status)
            .await?;
        self.described(call_id, &record).await
    }

    /// The record of a call the listener shows and the attach rule admits the party to, for the read `reads`.
    async fn record_for(
        &self,
        party: &Caller,
        call_id: CallId,
        listener: &ListenerConfig,
        reads: Reads,
    ) -> Result<CallRecord, CallRefused> {
        let record = self.record_seen_on(call_id, listener).await?;
        self.authz
            .authorize_attach(party, call_id, &record)
            .map_err(|not_authorized| refusing(call_id, &not_authorized))?;
        lookup::ensure_readable(call_id, &record, reads)?;
        Ok(record)
    }

    /// The record of the call, if the listener shows it.
    async fn record_seen_on(
        &self,
        call_id: CallId,
        listener: &ListenerConfig,
    ) -> Result<CallRecord, CallRefused> {
        let record = read_once_more(|| self.backend.call(&call_id))
            .await
            .map_err(CallRefused::Backend)?
            .ok_or(CallRefused::NotFound { call_id })?;
        self.authz
            .ensure_seen_on(listener, call_id, &record)
            .map_err(|not_authorized| refusing(call_id, &not_authorized))?;
        Ok(record)
    }

    /// The call a record describes, with the result a finished one kept, and whether it is a Broadcast.
    async fn described(
        &self,
        call_id: CallId,
        record: &CallRecord,
    ) -> Result<(CallLookup, bool), CallRefused> {
        let broadcast = lookup::is_broadcast(record);
        let found = match Found::of_record(call_id, Some(record))? {
            Found::Completed {
                op,
                outcome,
                cancel_requested,
            } => CallLookup::Finished {
                op,
                finished: self
                    .finished(
                        call_id,
                        &ResultHome::of_record(record),
                        &outcome,
                        lookup::streams(record),
                    )
                    .await?,
                cancel_requested,
            },
            Found::InProgress { op, progress } => CallLookup::InProgress { op, progress },
        };
        Ok((found, broadcast))
    }

    /// The result a finished call kept, which answers every party waiting on it. A call that streams tells no
    /// response, so the response its Responder sent is dropped before anything is done with it: whatever its bytes,
    /// the status is read as the outcome alone.
    async fn finished(
        &self,
        call_id: CallId,
        home: &ResultHome,
        completed: &Outcome,
        streams: bool,
    ) -> Result<Finished, CallRefused> {
        let result = read_once_more(|| self.backend.result(&call_id))
            .await
            .map_err(CallRefused::Backend)?;
        let stored = Finished::of_stored(call_id, completed, result)?.without_response_if(streams);
        Ok(self.opened(call_id, home, stored).await)
    }

    /// `finished` with the payloads of its response, its declared error and its branches opened. A result that
    /// cannot be opened is told as an `INTERNAL` outcome with no payload, never as bytes read as plaintext.
    async fn opened(&self, call_id: CallId, home: &ResultHome, finished: Finished) -> Finished {
        let opening = Opening::waiting(&self.seal, self.clock);
        if !opening.is_enabled() {
            return finished;
        }
        let id = call_id.to_string();
        let Finished {
            outcome,
            response,
            branches,
        } = finished;
        let mut opened_branches = Vec::with_capacity(branches.len());
        for branch in branches {
            opened_branches.push(open_branch(&opening, home, &id, branch).await);
        }
        let own = async {
            let response = open_response(&opening, home, &id, response).await?;
            let outcome = open_outcome(&opening, home, &id, outcome.clone()).await?;
            Ok::<_, crate::payload_seal::SealFailure>((outcome, response))
        }
        .await;
        match own {
            Ok((outcome, response)) => Finished {
                outcome,
                response,
                branches: opened_branches,
            },
            Err(failure) => Finished {
                outcome: unreadable(&outcome, &failure),
                response: Bytes::new(),
                branches: opened_branches,
            },
        }
    }

    /// Reads the attachment's call once.
    ///
    /// A read that finds Backend time past the call's deadline makes the deadline transition itself, which is
    /// what makes the end of a call prompt for every party instead of waiting for the `CallDeadline` reaper. An
    /// answer of `Stale` means the Backend's own clock disagrees or another node is handling it, so the
    /// attachment simply reads again.
    pub async fn poll(&self, attachment: &Attachment) -> Result<Waiting, CallRefused> {
        Ok(self.poll_reporting(attachment).await?.0)
    }

    /// [`Self::poll`], with the latest progress report the call's record held at the read that produced the
    /// result, which is the one read of the call the poll makes anyway. A wake that ends in an answer, a
    /// give-up or a refusal carries none: the party is sent no progress after its last frame.
    pub(crate) async fn poll_reporting(
        &self,
        attachment: &Attachment,
    ) -> Result<(Waiting, Option<Reported>), CallRefused> {
        let (waiting, progress, _home) = self.poll_homed(attachment).await?;
        Ok((waiting, progress))
    }

    /// [`Self::poll_reporting`], with whose results the call's payloads are, as the record it read says.
    pub(super) async fn poll_homed(
        &self,
        attachment: &Attachment,
    ) -> Result<(Waiting, Option<Reported>, ResultHome), CallRefused> {
        let call_id = attachment.call_id();
        let read = self.read(attachment).await?;
        if let Some(answer) = self.answer(call_id, &read.home, &read.step).await? {
            return Ok((Waiting::Answered(answer), None, read.home));
        }
        if let Step::Poll { after } = read.step {
            return Ok((Waiting::Poll { after }, read.progress, read.home));
        }
        let reached = reach_deadline(self.backend, call_id)
            .await
            .map_err(CallRefused::Backend)?;
        if reached == DeadlineReached::Stale {
            return Ok((self.read_again(), None, read.home));
        }
        let decided = self.read(attachment).await?;
        Ok(
            match self.answer(call_id, &decided.home, &decided.step).await? {
                Some(answer) => (Waiting::Answered(answer), None, decided.home),
                None => (self.read_again(), decided.progress, decided.home),
            },
        )
    }

    /// Waits until the attachment has its answer.
    pub async fn wait(&self, attachment: &Attachment) -> Result<Finished, CallRefused> {
        loop {
            match self.poll(attachment).await? {
                Waiting::Answered(finished) => return Ok(finished),
                Waiting::Poll { after } => wait_on(self.clock.local(), after).await,
            }
        }
    }

    /// What the attachment does with its call as this node reads both. Holding the attachment is the proof
    /// that the rules let this party wait on the call, so a read does not apply them again.
    async fn read(&self, attachment: &Attachment) -> Result<Read, CallRefused> {
        let call_id = attachment.call_id();
        let status = read_once_more(|| self.backend.call_status(&call_id))
            .await
            .map_err(CallRefused::Backend)?
            .ok_or(CallRefused::NotFound { call_id })?;
        let found = Found::of_status(call_id, &status)?;
        let now = self.backend_now(call_id)?;
        let step = step(&found, attachment, now, self.poll_interval);
        let progress = match (&step, &found) {
            (Step::Poll { .. }, Found::InProgress { progress, .. }) => {
                progress.progress.clone().map(|report| Reported {
                    report,
                    read_at: now,
                })
            }
            _ => None,
        };
        Ok(Read {
            step,
            progress,
            home: ResultHome::of_status(&status),
        })
    }

    /// What the step tells the attachment, reading the call's stored result where the answer is its response;
    /// `None` while nothing answers it yet.
    async fn answer(
        &self,
        call_id: CallId,
        home: &ResultHome,
        step: &Step,
    ) -> Result<Option<Finished>, CallRefused> {
        Ok(match step {
            Step::Completed(outcome) => Some(self.finished(call_id, home, outcome, false).await?),
            Step::Decided { outcome, branches } => Some(
                self.opened(
                    call_id,
                    home,
                    Finished::of_decision(outcome.clone(), branches.clone()),
                )
                .await,
            ),
            Step::GaveUp { attempts } => Some(Finished::of_outcome(gave_up(call_id, *attempts))),
            Step::Poll { .. } | Step::ReachDeadline => None,
        })
    }

    /// Nothing to answer yet: the call is read again a poll interval from now.
    fn read_again(&self) -> Waiting {
        Waiting::Poll {
            after: self.poll_interval,
        }
    }

    /// Backend time as this node reads it. A node whose clock leaves the Backend's range cannot say when any
    /// attachment runs out, so it refuses rather than guess.
    fn backend_now(&self, call_id: CallId) -> Result<Ts, CallRefused> {
        self.clock
            .backend_now()
            .map_err(|_out_of_range| CallRefused::BackendTimeOutOfRange { call_id })
    }
}

/// The answer a party the rules refused gets: the one a call that does not exist gets.
fn refusing(call_id: CallId, not_authorized: &NotAuthorized) -> CallRefused {
    log_refusal(not_authorized);
    CallRefused::NotFound { call_id }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
