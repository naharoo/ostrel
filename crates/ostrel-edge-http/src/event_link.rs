//! The party of an accepted call as the body of an event stream reaches it: what the conversation of the core
//! sends it is written as events, and what it sends is nothing but leaving.

use std::convert::Infallible;
use std::future::Future;

use ostrel_core::attachments::Finished;
use ostrel_core::call_conversation::{
    Answered, Asked, BranchSink, Cause, Drained, Open, PartyLink,
};
use ostrel_core::call_revision::CallTelling;
use ostrel_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode, Progress};
use serde_json::{Value, json};

use crate::call_document::{branch_document, final_document, outcome_document, progress_document};
use crate::sse::{Sent, SseEvent, SseWriter};
use crate::status::untold_result_outcome;

/// What a Responder's items that could not all be read are told as.
const ITEMS_NOT_FORWARDED: &str = "not every item the Responder sent could be forwarded";

/// The events of one followed call. The data of every event is JSON, whatever the request was, and told in
/// the revision the call ran under; where that revision could not be read, what only it tells ends the stream
/// with an `INTERNAL` outcome and is never left out.
pub struct EventLink {
    writer: SseWriter,
    telling: Option<CallTelling>,
    /// A branch could not be told: the stream goes on without branches until the call ends, and its final says
    /// the result cannot be told, with what the call did.
    branch_untold: bool,
}

impl EventLink {
    pub fn new(writer: SseWriter, telling: Option<CallTelling>) -> Self {
        Self {
            writer,
            telling,
            branch_untold: false,
        }
    }

    pub(crate) async fn send_event(&self, event: SseEvent) -> Open {
        match self.writer.event(&event).await {
            Sent::Delivered => Open::Yes,
            Sent::BodyDropped => Open::No,
        }
    }

    async fn end_with(&self, outcome: &Outcome) {
        let document = outcome_document(outcome, None)
            .map_or_else(|_untold| json!({}), |outcome| json!({ "outcome": outcome }));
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
    type Other = Infallible;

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
        match final_document(&finished, self.telling.as_ref()) {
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
            &Value::Object(serde_json::Map::new()),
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

    async fn next_asked(&mut self) -> Asked<Infallible> {
        self.writer.closed().await;
        Asked::Gone
    }

    async fn answer_other(&mut self, other: Infallible) -> Answered {
        match other {}
    }

    fn streaming(&self) -> bool {
        false
    }

    fn forward_stream(&mut self, _cause: Cause) -> impl Future<Output = Open> + Send {
        std::future::ready(Open::Yes)
    }

    fn stream_polls(&self) -> bool {
        false
    }

    fn drain_stream(&mut self) -> impl Future<Output = Drained> + Send {
        std::future::ready(Drained::Complete)
    }
}

#[cfg(test)]
#[path = "event_link_test.rs"]
mod event_link_test;
