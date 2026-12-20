//! What the caller of a streaming call sends after its call was accepted and what it is sent: the channels of the
//! call, written and forwarded one frame at a time for whichever listener carries the caller.

use std::future::Future;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use crate::admission::AdmittedCall;
use crate::call_conversation::{Cause, Drained, Open};
use crate::call_use_cases::{CallUseCases, ItemDirection};
use crate::stream_forward::StreamForward;
use crate::stream_items::ItemJudge;
use crate::stream_reader::{ChannelReader, CreditForwarder, Credits, StreamItem};
use crate::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};

/// The frames a call takes from its caller besides a cancel and a detach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    Nothing,
    /// Credits for the items the Responder sends.
    Credits,
    /// Items and a half-close for the Responder.
    Items,
    Both,
}

impl Takes {
    fn of(pattern: ExchangePattern) -> Self {
        match pattern {
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => Self::Nothing,
            ExchangePattern::RequestStream => Self::Credits,
            ExchangePattern::StreamRequest => Self::Items,
            ExchangePattern::Channel => Self::Both,
        }
    }

    /// What a call takes of its caller, nothing for one that has no stream.
    pub fn of_stream(stream: Option<&CallerStream>) -> Self {
        stream.map_or(Self::Nothing, CallerStream::takes)
    }

    pub fn items(self) -> bool {
        matches!(self, Self::Items | Self::Both)
    }

    pub fn credits(self) -> bool {
        matches!(self, Self::Credits | Self::Both)
    }
}

/// A frame the caller sent for the channels of its call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamFrame {
    Item { seq: u64, payload: Vec<u8> },
    HalfClose { seq: u64 },
    Credits { items: u32, bytes: u64 },
}

/// Where what the Responder wrote and the credits it granted are sent to the caller, each as its listener
/// frames it. Each says whether the caller can still be reached.
pub trait StreamSink: Send {
    fn item(&mut self, seq: u64, payload: &[u8]) -> impl Future<Output = Open> + Send;

    fn credits(&mut self, credits: Credits) -> impl Future<Output = Open> + Send;
}

/// The channels of one streaming call as its caller's conversation writes them and forwards them.
pub struct CallerStream {
    call_id: CallId,
    op: OpId,
    judge: Option<ItemJudge>,
    /// The call was ended for what an item did: what the caller sends from then on is dropped.
    ended: bool,
    takes: Takes,
    items: ChannelWriter,
    credits: ChannelGrants,
    /// The last grant of credits could not be made: the credit it asked for waits in `credits` for a grant, and
    /// the Responder may sit at zero credit with nothing in flight to bring another. The poll that reads the
    /// channels while the Responder may still send makes it again.
    grant_failed: bool,
    /// The call was ended `STREAM_INTERRUPTED` for a gap in a channel, which is asked once.
    gap_ended: bool,
    forward: Option<StreamForward>,
}

impl CallerStream {
    /// The stream of a call this node admitted, none for a call whose pattern takes no frame from its caller
    /// and for one that joined a call another caller opened.
    pub fn of(admitted: &AdmittedCall) -> Option<Self> {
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
            items: ChannelWriter::up(admitted.stream_place()),
            credits: ChannelGrants::down(admitted.call_id),
            grant_failed: false,
            gap_ended: false,
            forward: Some(StreamForward::new(
                takes
                    .credits()
                    .then(|| ChannelReader::down(admitted.stream_place())),
                admitted
                    .up_window
                    .filter(|_window| takes.items())
                    .map(|window| {
                        CreditForwarder::up(admitted.call_id, window.items, window.bytes)
                            .with_item_bound(
                                admitted
                                    .up_judge
                                    .as_ref()
                                    .map_or(0, ItemJudge::max_item_bytes),
                            )
                    }),
            )),
        })
    }

    /// Whether the channels are read again at the poll: the Responder may still send, or the caller waits for
    /// credit.
    pub fn polls(&self) -> bool {
        self.forward.as_ref().is_some_and(StreamForward::polls)
    }

    /// Sends the caller what the Responder wrote since the last time and the credits it granted. Whether the
    /// stream is still open to the caller.
    pub async fn forward(
        &mut self,
        calls: &CallUseCases,
        cause: Cause,
        sink: &mut impl StreamSink,
    ) -> Open {
        self.pass_over(calls, cause, sink).await.0
    }

    async fn pass_over(
        &mut self,
        calls: &CallUseCases,
        cause: Cause,
        sink: &mut impl StreamSink,
    ) -> (Open, bool) {
        if self.grant_failed {
            self.grant(calls, 0, 0).await;
        }
        let Some(forward) = self.forward.take() else {
            return (Open::Yes, false);
        };
        let (forward, passed) = forward
            .pass(
                std::sync::Arc::clone(&calls.read_stream),
                std::sync::Arc::clone(&calls.tell_credits),
                cause,
            )
            .await;
        self.forward = Some(forward);
        if passed.gap && !self.gap_ended {
            self.gap_ended = true;
            if let Err(failed) = (calls.interrupt_stream)(
                self.call_id,
                Some(ostrel_gateway_proto::detail_code::SEQ_GAP),
            )
            .await
            {
                self.gap_ended = false;
                tracing::warn!(reason = %failed, call_id = %self.call_id, "the call whose stream holds a gap could not be ended; the next pass asks again");
            }
        }
        for entry in passed.entries {
            if let StreamItem::Item { seq, payload, .. } = entry
                && let Open::No = sink.item(seq, &payload).await
            {
                return (Open::No, passed.incomplete);
            }
        }
        if let Some(credits) = passed.credits
            && let Open::No = sink.credits(credits).await
        {
            return (Open::No, passed.incomplete);
        }
        (Open::Yes, passed.incomplete)
    }

    /// Sends the caller every item the Responder wrote, which is all of them once the Responder has its result.
    /// Whether the channel was read to its end: only then may the final result follow.
    pub async fn drain(&mut self, calls: &CallUseCases, sink: &mut impl StreamSink) -> Drained {
        match self.pass_over(calls, Cause::Due, sink).await {
            (Open::No, _incomplete) => Drained::Gone,
            (Open::Yes, true) => Drained::Incomplete,
            (Open::Yes, false) => Drained::Complete,
        }
    }

    fn takes(&self) -> Takes {
        self.takes
    }

    /// Writes the frame the caller sent, which the caller's next frame waits for.
    pub async fn take(
        &mut self,
        calls: &CallUseCases,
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
                    return (calls.end_stream_violating)(self.call_id, outcome)
                        .await
                        .map_err(WriteRefused::Backend);
                }
                (calls.append_item)(self.items.clone(), seq, payload).await?;
                (calls.count_stream_item)(&self.op, ItemDirection::Up);
                Ok(())
            }
            StreamFrame::HalfClose { seq } => (calls.append_end)(self.items.clone(), seq).await,
            StreamFrame::Credits { items, bytes } => {
                self.grant(calls, items, bytes).await;
                Ok(())
            }
        }
    }

    /// Ends the call `STREAM_INTERRUPTED`: the node failed to send its caller what the Responder wrote, which the
    /// caller did not cause. Whether the Backend took it.
    pub async fn end_interrupted(&self, calls: &CallUseCases) -> bool {
        match (calls.interrupt_stream)(self.call_id, None).await {
            Ok(()) => true,
            Err(failed) => {
                tracing::warn!(reason = %failed, call_id = %self.call_id, "the call whose stream the node could not tell could not be ended");
                false
            }
        }
    }

    /// Grants the Responder `items` and `bytes` more to send. A grant the Backend could not take is made again at
    /// the next pass over the channels, which a caller that has nothing more to send, as over an event stream,
    /// would never bring by itself.
    pub async fn grant(&mut self, calls: &CallUseCases, items: u32, bytes: u64) {
        let (grants, granted) = (calls.grant_credits)(self.credits.clone(), items, bytes).await;
        self.credits = grants;
        self.grant_failed = granted.is_err();
        if let Err(failed) = granted {
            tracing::warn!(reason = %failed, "credits a caller granted could not be granted; they are granted again at the next pass");
        }
    }
}

#[cfg(test)]
#[path = "caller_stream_test.rs"]
mod caller_stream_test;
