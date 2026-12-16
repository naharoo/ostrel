//! A call followed as server-sent events: what `GET /v1/calls/{id}/events` answers, and what an invoke that asks
//! for an event stream is answered with. The conversation is the core's; this is its framing as events.

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use ostrel_config::ListenerKind;
use ostrel_core::admission::AdmittedCall;
use ostrel_core::admission::caller::Caller;
use ostrel_core::attachments::{Attached, Attachment, CallRefused, Finished};
use ostrel_core::call_conversation::{
    BranchFrames, Departure, Given, Open, PartyLink, ProgressFrames, Seams, cancel_departed_caller,
    converse_until_settled, send_branches,
};
use ostrel_core::call_log::CallLogContext;
use ostrel_core::call_revision::CallTelling;
use ostrel_core::caller_stream::CallerStream;
use ostrel_core::cancellation::CallRole;
use ostrel_core::waits::Waits;
use ostrel_core::wire_time::timestamp;
use ostrel_proto::detail_code::ACCEPT_UNSUPPORTED;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{Outcome, RejectReason};
use serde_json::json;
use tracing::{Instrument as _, Span};

use crate::call_document::instant;
use crate::call_resource::unknown_call;
use crate::edge::{EventStreamSlot, refusal};
use crate::event_link::EventLink;
use crate::http_calls::{HttpCalls, TellingOf};
use crate::negotiation::accepts_event_stream;
use crate::sse::{SseEvent, sse_channel_holding};
use crate::status::{DEPRECATION, ProblemExtras, problem, set_call_id_header};

/// What a followed call starts from.
enum Start {
    /// The call ended before the stream began: what it ended with is sent, and the stream ends.
    Ended(Finished),
    /// The call ended and no longer keeps its result: the outcome says how it ended.
    Expired(Outcome),
    /// The call goes on: it is followed until it ends.
    Going { attachment: Attachment },
}

/// What the response of a followed call holds for as long as it is open.
struct Holds {
    /// The stream of items a request-stream caller sends, which the followed call reads.
    stream: Option<CallerStream>,
    /// The event stream the party of the request holds open.
    slot: Option<EventStreamSlot>,
}

/// The role a followed call's party converses in. Nothing a party sends over an event stream asks the node to
/// cancel on its behalf, so no role is told apart: the cancel of a streaming caller that left is the node's own.
const FOLLOWING: CallRole = CallRole::Attached;

impl HttpCalls {
    /// `GET /v1/calls/{id}/events`: the current state of the call first, then what follows from it. A call that
    /// has ended is sent its `final` event and the stream ends, so a client that reconnects after missing one
    /// is told where the call ended; a call the party may not have is not found.
    pub(crate) async fn events_of(
        &self,
        caller: Caller,
        call_id: &str,
        headers: &HeaderMap,
        slot: Option<EventStreamSlot>,
    ) -> Response {
        if !accepts_event_stream(headers) {
            return refusal(
                RejectReason::Unsupported,
                ACCEPT_UNSUPPORTED,
                "the events of a call are served as text/event-stream",
            );
        }
        let Ok(call_id) = call_id.parse::<CallId>() else {
            return unknown_call();
        };
        let attached =
            (self.calls.attach)(caller.clone(), call_id, None, None, self.listener.clone()).await;
        let (start, trace) = match attached {
            Ok((Attached::Finished(finished), trace)) => (Start::Ended(finished), trace),
            Ok((Attached::Waiting(attachment), trace)) => (Start::Going { attachment }, trace),
            Err(expired @ CallRefused::ResultExpired { .. }) => {
                (Start::Expired(expired.outcome()), None)
            }
            Err(refused) => return problem(&refused.outcome(), &ProblemExtras::default()),
        };
        let telling = match &start {
            Start::Expired(_) => None,
            Start::Ended(_) | Start::Going { .. } => {
                self.read_telling(TellingOf::Call(call_id)).await.ok()
            }
        };
        let context = CallLogContext::of(call_id).caller(&caller);
        let span = match &trace {
            Some(trace) => context.in_call_trace(trace),
            None => context,
        }
        .span();
        self.follow(
            caller,
            call_id,
            telling,
            start,
            Holds { stream: None, slot },
            span,
        )
    }

    /// An invoke that asked for an event stream, whose call was admitted: its `accepted` event, then what
    /// follows from it.
    pub(crate) async fn follow_accepted(
        &self,
        caller: Caller,
        admitted: &AdmittedCall,
        span: Span,
        slot: Option<EventStreamSlot>,
    ) -> Response {
        let telling = self
            .read_telling(TellingOf::Op {
                op: admitted.op.clone(),
                revision: admitted.revision,
            })
            .await
            .ok();
        self.follow(
            caller,
            admitted.call_id,
            telling,
            Start::Going {
                attachment: Attachment::of_caller(admitted),
            },
            Holds {
                stream: CallerStream::of(admitted),
                slot,
            },
            span,
        )
    }

    /// The response whose body is the events of the call, written by a task of its own that ends with the
    /// call or with the body.
    fn follow(
        &self,
        caller: Caller,
        call_id: CallId,
        telling: Option<CallTelling>,
        start: Start,
        holds: Holds,
        span: Span,
    ) -> Response {
        let Holds { stream, slot } = holds;
        let (writer, body) = sse_channel_holding(slot);
        let mut response = Response::new(body);
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        set_call_id_header(headers, call_id);
        if telling.as_ref().is_some_and(CallTelling::deprecated) {
            headers.insert(DEPRECATION, HeaderValue::from_static("true"));
        }
        let answers = self.clone();
        let mut link = EventLink::new(writer, call_id, telling);
        if let Some(stream) = stream {
            link = link.streaming(self.calls.clone(), stream);
        }
        tokio::spawn(
            async move {
                answers.converse(&caller, start, &mut link).await;
            }
            .instrument(span),
        );
        response
    }

    async fn converse(&self, caller: &Caller, start: Start, link: &mut EventLink) {
        match start {
            Start::Expired(outcome) => link.end_refused(outcome).await,
            Start::Ended(finished) => {
                let mut given = Given::of(BranchFrames::Wanted);
                let owed = given.owed_by(&finished);
                if let Open::No = send_branches(&mut given, owed, link).await {
                    return;
                }
                link.end_finished(finished).await;
            }
            Start::Going { attachment } => {
                let waits = self.conversation_waits();
                let seams = Seams {
                    calls: &self.calls,
                    waits: &waits,
                    drain: &self.drain,
                    keepalive_interval: self.settings.sse_keepalive_interval,
                    departure: Departure::CancelsUnlessDraining,
                    surface: ListenerKind::Http,
                };
                let accepted = json!({
                    "callId": attachment.call_id().to_string(),
                    "deadline": instant(&timestamp(attachment.deadline())),
                });
                if let Open::No = link.send_event(SseEvent::new("accepted", &accepted)).await {
                    if PartyLink::streaming(&*link) {
                        cancel_departed_caller(seams, caller, attachment.call_id()).await;
                    }
                    return;
                }
                converse_until_settled(
                    seams,
                    caller,
                    attachment,
                    FOLLOWING,
                    (BranchFrames::Wanted, ProgressFrames::Wanted),
                    link,
                )
                .await;
            }
        }
    }

    /// The waits of the conversation of the core, which a followed call keeps on the waits of the HTTP edge: its
    /// reads between polls on the poll of the edge, and its keepalive on a wait of its own.
    fn conversation_waits(&self) -> Waits {
        Waits {
            keepalive: self.waits.keepalive.clone(),
            claim: self.waits.poll.clone(),
            heartbeat_deadline: self.waits.poll.clone(),
            attachment_poll: self.waits.poll.clone(),
            stream_poll: self.waits.poll.clone(),
            call_watch: self.waits.call_watch.clone(),
        }
    }
}

#[cfg(test)]
#[path = "call_events_test.rs"]
mod call_events_test;

#[cfg(test)]
#[path = "request_stream_test.rs"]
mod request_stream_test;
