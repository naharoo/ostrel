//! What the caller of a streaming call sends after its call was accepted: its items, its half-close and the
//! credits it grants, written to the channels of the call one frame at a time.

use ostrel_core::admission::AdmittedCall;
use ostrel_core::stream_reader::{ChannelReader, CreditForwarder, StreamItem};
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, InvokeServerFrame};

use crate::gateway::GatewayService;
use crate::gateway::accepted_call::Open;
use crate::gateway::frame_stream::FrameSink;
use crate::gateway::frames::{credits_frame, item_frame};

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

/// Why the stream of a call is forwarded: something told the conversation of activity, or the poll came due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    Woken,
    Due,
}

/// The channels of one streaming call as its caller's conversation writes them and forwards them.
pub(crate) struct CallerStream {
    takes: Takes,
    items: ChannelWriter,
    credits: ChannelGrants,
    /// Reads what the Responder sends, until its end marker was forwarded or the channel was found with a gap.
    reader: Option<ChannelReader>,
    /// Tells the caller the credits the Responder grants on what the caller sends.
    told: Option<CreditForwarder>,
    /// Whether the caller has used all the credit it was told, which is when the grant is read at each poll.
    blocked: bool,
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
            takes,
            items: ChannelWriter::up(admitted.call_id),
            credits: ChannelGrants::down(admitted.call_id),
            reader: takes
                .credits()
                .then(|| ChannelReader::down(admitted.call_id)),
            told: admitted
                .up_window
                .filter(|_window| takes.items())
                .map(|window| CreditForwarder::up(admitted.call_id, window.items, window.bytes)),
            blocked: false,
        })
    }

    /// Whether the channels are read again at the poll: the Responder may still send, or the caller waits for
    /// credit.
    pub(crate) fn polls(&self) -> bool {
        self.reader.is_some() || self.blocked
    }

    /// Sends the caller what the Responder wrote since the last time and the credits it granted. The credits are
    /// read when the stream was woken, and at a poll only while the caller has used all it was told. A read the
    /// Backend failed is left to the next wake. Whether the stream is still open to the caller.
    pub(crate) async fn forward(
        &mut self,
        service: &GatewayService,
        cause: Cause,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> Open {
        if let Open::No = self.send_items(service, sink).await {
            return Open::No;
        }
        self.tell_credits(service, cause, sink).await
    }

    /// Sends the caller every item the Responder wrote, which is all of them once the Responder has its result.
    pub(crate) async fn drain(
        &mut self,
        service: &GatewayService,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> Open {
        self.send_items(service, sink).await
    }

    async fn send_items(
        &mut self,
        service: &GatewayService,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> Open {
        while let Some(reader) = self.reader.take() {
            let (reader, read) = (service.calls.read_stream)(reader).await;
            let batch = match read {
                Ok(batch) => batch,
                Err(failed) => {
                    tracing::warn!(reason = %failed, "the items a Responder wrote could not be read; the next wake reads them");
                    self.reader = Some(reader);
                    return Open::Yes;
                }
            };
            let ended = batch
                .entries
                .iter()
                .any(|entry| matches!(entry, StreamItem::End { .. }));
            for entry in batch.entries {
                if let StreamItem::Item { seq, payload } = entry
                    && sink.send(item_frame(seq, payload.to_vec())).await.is_err()
                {
                    return Open::No;
                }
            }
            if batch.gap {
                tracing::error!(
                    "the channel of the Responder holds a gap; nothing past it is sent to the caller"
                );
                return Open::Yes;
            }
            if !ended {
                self.reader = Some(reader);
            }
            if !batch.more {
                break;
            }
        }
        Open::Yes
    }

    async fn tell_credits(
        &mut self,
        service: &GatewayService,
        cause: Cause,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> Open {
        if cause == Cause::Due && !self.blocked {
            return Open::Yes;
        }
        let Some(forwarder) = self.told.take() else {
            return Open::Yes;
        };
        let (forwarder, told) = (service.calls.tell_credits)(forwarder).await;
        self.told = Some(forwarder);
        match told {
            Ok(forward) => {
                self.blocked = forward.blocked;
                if let Some(credits) = forward.credits
                    && sink
                        .send(credits_frame(credits.items, credits.bytes))
                        .await
                        .is_err()
                {
                    return Open::No;
                }
            }
            Err(failed) => {
                tracing::warn!(reason = %failed, "the credits a Responder granted could not be read; the next wake reads them");
            }
        }
        Open::Yes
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
        match frame {
            StreamFrame::Item { seq, payload } => {
                (service.calls.append_item)(self.items.clone(), seq, payload).await
            }
            StreamFrame::HalfClose { seq } => {
                (service.calls.append_end)(self.items.clone(), seq).await
            }
            StreamFrame::Credits { items, bytes } => {
                let (grants, granted) =
                    (service.calls.grant_credits)(self.credits.clone(), items, bytes).await;
                self.credits = grants;
                granted
            }
        }
    }
}

#[cfg(test)]
#[path = "caller_stream_test.rs"]
mod caller_stream_test;
