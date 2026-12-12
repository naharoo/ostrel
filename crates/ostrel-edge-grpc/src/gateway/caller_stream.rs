//! What the caller of a streaming call sends after its call was accepted: its items, its half-close and the
//! credits it grants, written to the channels of the call one frame at a time.

use ostrel_core::admission::AdmittedCall;
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;

use crate::gateway::GatewayService;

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

/// The channels of one streaming call as its caller's conversation writes them.
pub(crate) struct CallerStream {
    takes: Takes,
    items: ChannelWriter,
    credits: ChannelGrants,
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
        })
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
