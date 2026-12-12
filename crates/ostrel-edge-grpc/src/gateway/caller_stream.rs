//! What the caller of a streaming call sends after its call was accepted: its items, its half-close and the
//! credits it grants, written to the channels of the call one frame at a time.

use ostrel_core::admission::AdmittedCall;
use std::sync::Arc;

use ostrel_core::stream_items::ItemJudge;
use ostrel_core::stream_reader::{ChannelReader, CreditForwarder, StreamItem};
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_proto::identifiers::{CallId, OpId};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, InvokeServerFrame};

use crate::gateway::GatewayService;
use crate::gateway::accepted_call::Open;
use crate::gateway::frame_stream::FrameSink;
use crate::gateway::frames::{credits_frame, item_frame};
use crate::gateway::stream_forward::{Cause, StreamForward};
use crate::gateway::use_cases::ItemDirection;

/// The frames a call takes from its caller besides a cancel and a detach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Takes {
    Nothing,
    /// Credits for the items the Responder sends.
    Credits,
    /// Items and a half-close for the Responder.
    Items,
    Both,
}

impl Takes {
    pub(crate) fn of(pattern: ExchangePattern) -> Self {
        match pattern {
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => Self::Nothing,
            ExchangePattern::RequestStream => Self::Credits,
            ExchangePattern::StreamRequest => Self::Items,
            ExchangePattern::Channel => Self::Both,
        }
    }

    /// What a call takes of its caller, nothing for one that has no stream.
    pub(crate) fn of_stream(stream: Option<&CallerStream>) -> Self {
        stream.map_or(Self::Nothing, CallerStream::takes)
    }

    pub(crate) fn items(self) -> bool {
        matches!(self, Self::Items | Self::Both)
    }

    pub(crate) fn credits(self) -> bool {
        matches!(self, Self::Credits | Self::Both)
    }
}

/// A frame the caller sent for the channels of its call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StreamFrame {
    Item { seq: u64, payload: Vec<u8> },
    HalfClose { seq: u64 },
    Credits { items: u32, bytes: u64 },
}

/// What a drain of the channel the Responder wrote found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drained {
    /// Every item was forwarded, so the `Final` frame may follow.
    Complete,
    /// A read failed or the channel holds a gap: items are missing.
    Incomplete,
    /// The caller is gone.
    Gone,
}

/// The channels of one streaming call as its caller's conversation writes them and forwards them.
pub(crate) struct CallerStream {
    call_id: CallId,
    op: OpId,
    judge: Option<ItemJudge>,
    /// The call was ended for what an item did: what the caller sends from then on is dropped.
    ended: bool,
    takes: Takes,
    items: ChannelWriter,
    credits: ChannelGrants,
    forward: Option<StreamForward>,
}

impl CallerStream {
    /// The stream of a call this node admitted, none for a call whose pattern takes no frame from its caller
    /// and for one that joined a call another caller opened.
    pub(crate) fn of(admitted: &AdmittedCall) -> Option<Self> {
        let takes = Takes::of(admitted.exchange_pattern);
        if admitted.attached || takes == Takes::Nothing {
            return None;
        }
        Some(Self {
            call_id: admitted.call_id,
            op: admitted.op.clone(),
            judge: admitted.up_judge.clone(),
            ended: false,
            takes,
            items: ChannelWriter::up(admitted.call_id),
            credits: ChannelGrants::down(admitted.call_id),
            forward: Some(StreamForward::new(
                takes
                    .credits()
                    .then(|| ChannelReader::down(admitted.call_id)),
                admitted
                    .up_window
                    .filter(|_window| takes.items())
                    .map(|window| {
                        CreditForwarder::up(admitted.call_id, window.items, window.bytes)
                    }),
            )),
        })
    }

    /// Whether the channels are read again at the poll: the Responder may still send, or the caller waits for
    /// credit.
    pub(crate) fn polls(&self) -> bool {
        self.forward.as_ref().is_some_and(StreamForward::polls)
    }

    /// Sends the caller what the Responder wrote since the last time and the credits it granted. Whether the
    /// stream is still open to the caller.
    pub(crate) async fn forward(
        &mut self,
        service: &GatewayService,
        cause: Cause,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> Open {
        self.pass_over(service, cause, sink).await.0
    }

    async fn pass_over(
        &mut self,
        service: &GatewayService,
        cause: Cause,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> (Open, bool) {
        let Some(forward) = self.forward.take() else {
            return (Open::Yes, false);
        };
        let (forward, passed) = forward
            .pass(
                Arc::clone(&service.calls.read_stream),
                Arc::clone(&service.calls.tell_credits),
                cause,
            )
            .await;
        self.forward = Some(forward);
        for entry in passed.entries {
            if let StreamItem::Item { seq, payload } = entry
                && sink.send(item_frame(seq, payload.to_vec())).await.is_err()
            {
                return (Open::No, passed.incomplete);
            }
        }
        if let Some(credits) = passed.credits
            && sink
                .send(credits_frame(credits.items, credits.bytes))
                .await
                .is_err()
        {
            return (Open::No, passed.incomplete);
        }
        (Open::Yes, passed.incomplete)
    }

    /// Sends the caller every item the Responder wrote, which is all of them once the Responder has its result.
    /// Whether the channel was read to its end: only then may the `Final` frame follow.
    pub(crate) async fn drain(
        &mut self,
        service: &GatewayService,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> Drained {
        match self.pass_over(service, Cause::Due, sink).await {
            (Open::No, _incomplete) => Drained::Gone,
            (Open::Yes, true) => Drained::Incomplete,
            (Open::Yes, false) => Drained::Complete,
        }
    }

    pub(crate) fn takes(&self) -> Takes {
        self.takes
    }

    /// Writes the frame the caller sent, which the caller's next frame waits for.
    pub(crate) async fn take(
        &mut self,
        service: &GatewayService,
        frame: StreamFrame,
    ) -> Result<(), WriteRefused> {
        if self.ended {
            return Ok(());
        }
        match frame {
            StreamFrame::Item { seq, payload } => {
                if let Some(judge) = &mut self.judge
                    && let Err(violation) = judge.judge(&payload)
                {
                    let outcome = judge.outcome(&violation);
                    self.ended = true;
                    return (service.calls.end_stream_violating)(self.call_id, outcome)
                        .await
                        .map_err(WriteRefused::Backend);
                }
                (service.calls.append_item)(self.items.clone(), seq, payload).await?;
                (service.calls.count_stream_item)(&self.op, ItemDirection::Up);
                Ok(())
            }
            StreamFrame::HalfClose { seq } => {
                (service.calls.append_end)(self.items.clone(), seq).await
            }
            StreamFrame::Credits { items, bytes } => {
                let (grants, granted) =
                    (service.calls.grant_credits)(self.credits.clone(), items, bytes).await;
                self.credits = grants;
                if let Err(failed) = granted {
                    tracing::warn!(reason = %failed, "credits a caller granted could not be granted; the next credits carry them");
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
#[path = "caller_stream_test.rs"]
mod caller_stream_test;
