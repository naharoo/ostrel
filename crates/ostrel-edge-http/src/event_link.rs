//! The party of an accepted call as the body of an event stream reaches it: what the conversation of the core
//! sends it is written as events, and what it sends is nothing but leaving.

use std::future::Future;

use ostrel_core::attachments::Finished;
use ostrel_core::call_conversation::{
    Answered, Asked, BranchSink, Cause, Drained, Open, PartyLink,
};
use ostrel_core::call_revision::CallTelling;
use ostrel_core::call_use_cases::CallUseCases;
use ostrel_core::caller_stream::{CallerStream, StreamSink};
use ostrel_core::stream_reader::Credits;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, Executed, Outcome, OutcomeCode, Progress,
};
use serde_json::json;

use crate::call_document::{
    bare_outcome_document, branch_document, final_document, item_document, progress_document,
    stream_final_document,
};
use crate::sse::{Sent, SseEvent, SseWriter};
use crate::status::untold_result_outcome;

/// What a Responder's items that could not all be read are told as.
const ITEMS_NOT_FORWARDED: &str = "not every item the Responder sent could be forwarded";

/// The events of one followed call. The data of every event is JSON, whatever the request was, and told in
/// the revision the call ran under; where that revision could not be read, what only it tells ends the stream
/// with an `INTERNAL` outcome and is never left out.
pub(crate) struct EventLink {
    writer: SseWriter,
    call_id: CallId,
    telling: Option<CallTelling>,
    /// A branch could not be told: the stream goes on without branches until the call ends, and its final says
    /// the result cannot be told, with what the call did.
    branch_untold: bool,
    /// The channels of a call whose Responder streams to the caller.
    stream: Option<StreamSide>,
    /// The node ended the call because an item could not be told, which the client did not cause.
    interrupted: bool,
}

struct StreamSide {
    calls: CallUseCases,
    stream: CallerStream,
}

impl EventLink {
    pub(crate) fn new(writer: SseWriter, call_id: CallId, telling: Option<CallTelling>) -> Self {
        Self {
            writer,
            call_id,
            telling,
            branch_untold: false,
            stream: None,
            interrupted: false,
        }
    }

    /// This link for a call whose Responder streams to the caller: the items it writes are events, and each is
    /// granted back to it as the connection takes the event.
    #[must_use]
    pub(crate) fn streaming(mut self, calls: CallUseCases, stream: CallerStream) -> Self {
        self.stream = Some(StreamSide { calls, stream });
        self
    }

    pub(crate) async fn send_event(&self, event: SseEvent) -> Open {
        match self.writer.event(&event).await {
            Sent::Delivered => Open::Yes,
            Sent::BodyDropped => Open::No,
        }
    }

    async fn end_with(&self, outcome: &Outcome) {
        let document = json!({ "outcome": bare_outcome_document(outcome) });
        self.send_event(SseEvent::new("final", &document)).await;
    }

    async fn end_untold(&self, ended: Option<&Outcome>) {
        self.end_with(&untold_result_outcome(ended)).await;
    }
}

impl BranchSink for EventLink {
    async fn branch(&mut self, result: BranchResult) -> Open {
        if self.branch_untold {
            return Open::Yes;
        }
        match branch_document(&result, self.telling.as_ref()) {
            Ok(document) => self.send_event(SseEvent::new("branch", &document)).await,
            Err(refused) => {
                tracing::warn!(group = %result.group, reason = %refused, "a branch cannot be told");
                self.branch_untold = true;
                Open::Yes
            }
        }
    }
}

impl PartyLink for EventLink {
    type Other = Credits;

    async fn progress(&mut self, report: Progress) -> Open {
        self.send_event(SseEvent::new("progress", &progress_document(&report)))
            .await
    }

    async fn keepalive(&mut self) -> Open {
        match self.writer.keepalive().await {
            Sent::Delivered => Open::Yes,
            Sent::BodyDropped => Open::No,
        }
    }

    async fn end_finished(&mut self, finished: Finished) {
        if self.branch_untold {
            self.end_untold(Some(&finished.outcome)).await;
            return;
        }
        let document = if self.stream.is_some() {
            stream_final_document(&finished, self.telling.as_ref())
        } else {
            final_document(&finished, self.telling.as_ref())
        };
        match document {
            Ok(document) => {
                self.send_event(SseEvent::new("final", &document)).await;
            }
            Err(refused) => {
                tracing::warn!(reason = %refused, "the result of a call cannot be told");
                self.end_untold(Some(&finished.outcome)).await;
            }
        }
    }

    async fn end_refused(&mut self, outcome: Outcome) {
        self.end_with(&outcome).await;
    }

    async fn end_moved(&mut self) {
        self.send_event(SseEvent::new(
            "reconnect",
            &json!({ "callId": self.call_id.to_string() }),
        ))
        .await;
    }

    async fn end_items_not_forwarded(&mut self) {
        self.end_with(&Outcome {
            code: OutcomeCode::StreamInterrupted.into(),
            executed: Executed::Unknown.into(),
            detail: ITEMS_NOT_FORWARDED.to_owned(),
            ..Outcome::default()
        })
        .await;
    }

    async fn next_asked(&mut self) -> Asked<Credits> {
        match self.writer.taken().await {
            Some(credit) => Asked::Other(credit),
            None => Asked::Gone,
        }
    }

    async fn answer_other(&mut self, credit: Credits) -> Answered {
        if let Some(side) = self.stream.as_mut() {
            side.stream
                .grant(&side.calls, credit.items, credit.bytes)
                .await;
        }
        Answered::Go
    }

    fn streaming(&self) -> bool {
        self.stream.is_some()
    }

    async fn forward_stream(&mut self, cause: Cause) -> Open {
        let Some(side) = self.stream.as_mut() else {
            return Open::Yes;
        };
        let mut items = ItemEvents {
            writer: &self.writer,
            telling: self.telling.as_ref(),
            untold: false,
        };
        let open = side.stream.forward(&side.calls, cause, &mut items).await;
        if items.untold {
            self.interrupted = side.stream.end_interrupted(&side.calls).await;
        }
        open
    }

    fn call_ended_by_node(&self) -> bool {
        self.interrupted
    }

    fn stream_polls(&self) -> bool {
        self.stream.as_ref().is_some_and(|side| side.stream.polls())
    }

    async fn drain_stream(&mut self) -> Drained {
        let Some(side) = self.stream.as_mut() else {
            return Drained::Complete;
        };
        let mut items = ItemEvents {
            writer: &self.writer,
            telling: self.telling.as_ref(),
            untold: false,
        };
        let drained = side.stream.drain(&side.calls, &mut items).await;
        if items.untold {
            self.interrupted = side.stream.end_interrupted(&side.calls).await;
        }
        drained
    }
}

/// The items the Responder wrote, as the events of the body. An item the revision cannot tell is never left out:
/// the stream ends with the outcome that says so.
struct ItemEvents<'a> {
    writer: &'a SseWriter,
    telling: Option<&'a CallTelling>,
    /// An item could not be told.
    untold: bool,
}

impl StreamSink for ItemEvents<'_> {
    async fn item(&mut self, seq: u64, payload: &[u8]) -> Open {
        let sent = match item_document(payload, self.telling) {
            Ok(document) => {
                let credit = Credits {
                    items: 1,
                    bytes: payload.len() as u64,
                };
                let event = SseEvent::new("item", &document).with_id(seq);
                self.writer.event_with_credit(&event, credit).await
            }
            Err(refused) => {
                tracing::warn!(seq, reason = %refused, "an item of a stream cannot be told");
                let outcome = untold_result_outcome(None);
                let document = json!({ "outcome": bare_outcome_document(&outcome) });
                self.writer.event(&SseEvent::new("final", &document)).await;
                self.untold = true;
                return Open::No;
            }
        };
        match sent {
            Sent::Delivered => Open::Yes,
            Sent::BodyDropped => Open::No,
        }
    }

    fn credits(&mut self, _credits: Credits) -> impl Future<Output = Open> + Send {
        std::future::ready(Open::Yes)
    }
}

#[cfg(test)]
#[path = "event_link_test.rs"]
mod event_link_test;
