//! What a streaming call's channels hold, for the control plane: sequences, bytes, grant and close, never an item.

use ostrel_backend::types::{StreamDirection, StreamRef, StreamState};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

/// One channel of a streaming call, as the Backend holds it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelView {
    pub last_seq: u64,
    pub bytes_sent: u64,
    pub granted_seq: u64,
    pub granted_bytes: u64,
    pub half_closed: bool,
}

/// The channels a streaming call has: `up` runs from the caller to the Responder, `down` the other way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamView {
    pub up: Option<ChannelView>,
    pub down: Option<ChannelView>,
}

impl From<StreamState> for ChannelView {
    fn from(state: StreamState) -> Self {
        let StreamState {
            granted_seq,
            granted_bytes,
            last_seq,
            cum_bytes,
            closed,
            call_terminal: _,
        } = state;
        Self {
            last_seq,
            bytes_sent: cum_bytes,
            granted_seq,
            granted_bytes,
            half_closed: closed,
        }
    }
}

/// The view of the call's channels; none for a pattern that is not a stream, which the Backend is not asked about.
pub async fn stream_view(
    backend: &dyn Backend,
    call_id: CallId,
    pattern: ExchangePattern,
) -> Result<Option<StreamView>, BackendError> {
    let (has_up, has_down) = match pattern {
        ExchangePattern::Channel => (true, true),
        ExchangePattern::RequestStream => (false, true),
        ExchangePattern::StreamRequest => (true, false),
        ExchangePattern::Unspecified | ExchangePattern::RequestResponse => return Ok(None),
    };
    let read = |direction| async move {
        backend
            .stream_state(&StreamRef { call_id, direction })
            .await
            .map(ChannelView::from)
    };
    Ok(Some(StreamView {
        up: if has_up {
            Some(read(StreamDirection::Up).await?)
        } else {
            None
        },
        down: if has_down {
            Some(read(StreamDirection::Down).await?)
        } else {
            None
        },
    }))
}

#[cfg(test)]
#[path = "stream_view_test.rs"]
mod stream_view_test;
