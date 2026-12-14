//! A call followed as server-sent events: what `GET /v1/calls/{id}/events` answers, and what an invoke that asks
//! for an event stream is answered with. The conversation is the core's; this is its framing as events.

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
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
use ostrel_core::cancellation::{CallRole, CancelReason};
use ostrel_core::waits::Waits;
use ostrel_core::wire_time::timestamp;
use ostrel_proto::detail_code::ACCEPT_UNSUPPORTED;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, RejectReason};
use serde_json::json;
use tracing::Instrument as _;

use crate::call_document::instant;
use crate::call_resource::unknown_call;
use crate::edge::refusal;
use crate::event_link::EventLink;
use crate::http_calls::{HttpCalls, TellingOf};
use crate::negotiation::accepts_event_stream;
use crate::sse::{SseEvent, sse_channel};
use crate::status::{ProblemExtras, problem, set_call_id_header};

/// Why an op that streams items to the Responder is not answered as an event stream where its call was
/// admitted: the cancel of the call is told with it.
const STREAM_NOT_SERVED: &str = ACCEPT_UNSUPPORTED;

/// What a followed call starts from.
enum Start {
    /// The call ended before the stream began: what it ended with is sent, and the stream ends.
    Ended(Finished),
    /// The call ended and no longer keeps its result: the outcome says how it ended.
    Expired(Outcome),
    /// The call goes on: it is followed until it ends.
    Going { attachment: Attachment },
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
        let start = match attached {
            Ok(Attached::Finished(finished)) => Start::Ended(finished),
            Ok(Attached::Waiting(attachment)) => Start::Going { attachment },
            Err(expired @ CallRefused::ResultExpired { .. }) => Start::Expired(expired.outcome()),
            Err(refused) => return problem(&refused.outcome(), &ProblemExtras::default()),
        };
        let telling = match &start {
            Start::Expired(_) => None,
            Start::Ended(_) | Start::Going { .. } => {
                self.read_telling(TellingOf::Call(call_id)).await.ok()
            }
        };
        self.follow(caller, call_id, telling, start, None)
    }

    /// An invoke that asked for an event stream, whose call was admitted: its `accepted` event, then what
    /// follows from it. An op whose caller would send items is not answered this way: the call is cancelled, so
    /// that nothing runs for a caller that was told it cannot be answered.
    pub(crate) async fn follow_accepted(
        &self,
        caller: Caller,
        admitted: &AdmittedCall,
    ) -> Response {
        if matches!(
            admitted.exchange_pattern,
            ExchangePattern::StreamRequest | ExchangePattern::Channel
        ) {
            self.cancel_unserved(&caller, admitted).await;
            return refusal(
                RejectReason::Unsupported,
                ACCEPT_UNSUPPORTED,
                "an op that takes items from its caller is not answered as an event stream: ask for application/json or application/x-protobuf",
            );
        }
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
            CallerStream::of(admitted),
        )
    }

    /// Cancels the call the admission created for a request the edge refuses. A streaming op takes no idempotency
    /// key, so no admission joins another party's call to it: the call cancelled is the caller's own.
    #[expect(
        clippy::expect_used,
        reason = "the reason is a constant short text, which a cancel reason always takes"
    )]
    async fn cancel_unserved(&self, caller: &Caller, admitted: &AdmittedCall) {
        let reason = CancelReason::try_from(STREAM_NOT_SERVED)
            .expect("the reason of a refused stream is a short text");
        if let Err(refused) =
            (self.calls.cancel_unruled)(admitted.call_id, caller.client.id.clone(), reason).await
        {
            tracing::warn!(call_id = %admitted.call_id, reason = %refused, "the call that cannot be answered as an event stream could not be cancelled");
        }
    }

    /// The response whose body is the events of the call, written by a task of its own that ends with the
    /// call or with the body.
    fn follow(
        &self,
        caller: Caller,
        call_id: CallId,
        telling: Option<CallTelling>,
        start: Start,
        stream: Option<CallerStream>,
    ) -> Response {
        let (writer, body) = sse_channel();
        let mut response = Response::new(body);
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        set_call_id_header(headers, call_id);
        if telling.as_ref().is_some_and(CallTelling::deprecated) {
            headers.insert("deprecation", HeaderValue::from_static("true"));
        }
        let answers = self.clone();
        let span = CallLogContext::of(call_id).caller(&caller).span();
        let mut link = EventLink::new(writer, telling);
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
