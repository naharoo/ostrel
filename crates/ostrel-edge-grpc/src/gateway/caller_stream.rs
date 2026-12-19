//! What the caller of a streaming call is sent as frames of its `Invoke`.

use ostrel_core::call_conversation::Open;
use ostrel_core::caller_stream::StreamSink;
use ostrel_core::stream_reader::Credits;
use ostrel_gateway_proto::ostrel::gateway::v1::InvokeServerFrame;

use crate::gateway::frame_stream::FrameSink;
use crate::gateway::frames::{credits_frame, item_frame};

/// Writes the items and the credits of a streaming call to the `Invoke` of its caller.
pub(crate) struct CallerFrames<'a>(pub(crate) &'a FrameSink<InvokeServerFrame>);

impl StreamSink for CallerFrames<'_> {
    async fn item(&mut self, seq: u64, payload: &[u8]) -> Open {
        open_if_sent(self.0.send(item_frame(seq, payload.to_vec())).await.is_ok())
    }

    async fn credits(&mut self, credits: Credits) -> Open {
        open_if_sent(
            self.0
                .send(credits_frame(credits.items, credits.bytes))
                .await
                .is_ok(),
        )
    }
}

fn open_if_sent(sent: bool) -> Open {
    if sent { Open::Yes } else { Open::No }
}

#[cfg(test)]
#[path = "caller_stream_test.rs"]
mod caller_stream_test;
