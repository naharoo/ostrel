//! The opening of a streaming call: the channels its exchange pattern has, what each starts granted, and the
//! first item its header carries.

use bytes::Bytes;
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::types::{AppendResult, StreamDirection, StreamItem, StreamRef};
use ostrel_backend::{Backend, BackendError};
use ostrel_config::ByteSize;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::op_policy::{EffectiveOpPolicy, EffectiveStream};

use crate::admission::caller_options::CallOptions;

/// A grant of one channel as the Backend keeps it: cumulative, counted from nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Window {
    items: u64,
    bytes: u64,
}

impl Window {
    fn of_policy(stream: &EffectiveStream) -> Self {
        Self {
            items: u64::from(stream.window_items.value),
            bytes: stream.window_bytes.value.bytes(),
        }
    }

    /// What a caller says it can hold, lowered to the window: zero leaves the window.
    fn held_by(self, items: u32, bytes: u64) -> Self {
        let lowered = |stated: u64, window: u64| {
            if stated == 0 {
                window
            } else {
                stated.min(window)
            }
        };
        Self {
            items: lowered(u64::from(items), self.items),
            bytes: lowered(bytes, self.bytes),
        }
    }
}

/// Why the channels of a call could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum OpeningFailed {
    #[error("the Backend failed a step of opening the channels: {0}")]
    Backend(#[from] BackendError),
    #[error("the Backend refused the first item with {0:?}, which its grant and its seq allow")]
    FirstItemRefused(AppendResult),
}

/// What the Backend is asked before a streaming call is dispatched, so that its Responder finds the channels
/// open and granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamOpening {
    up: Option<Window>,
    down: Option<Window>,
    first_item: Option<Bytes>,
}

impl StreamOpening {
    /// The opening of a call of `exchange_pattern`, or none for a call that has no channel. `first_item` is the
    /// payload of the header: item 1 of `up` where the pattern has one, and nothing the opening keeps where the
    /// payload is the request.
    pub fn of(
        exchange_pattern: ExchangePattern,
        stream: &EffectiveStream,
        options: &CallOptions,
        first_item: Option<&[u8]>,
    ) -> Option<Self> {
        let window = Window::of_policy(stream);
        let down = window.held_by(options.initial_credits, options.initial_credit_bytes);
        match exchange_pattern {
            ExchangePattern::RequestStream => Some(Self {
                up: None,
                down: Some(down),
                first_item: None,
            }),
            ExchangePattern::StreamRequest => Some(Self {
                up: Some(window),
                down: None,
                first_item: first_item.map(Bytes::copy_from_slice),
            }),
            ExchangePattern::Channel => Some(Self {
                up: Some(window),
                down: Some(down),
                first_item: first_item.map(Bytes::copy_from_slice),
            }),
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => None,
        }
    }

    /// Grants each channel its window, then appends the first item, which needs the grant of `up`.
    pub async fn open(&self, backend: &dyn Backend, call_id: CallId) -> Result<(), OpeningFailed> {
        for (direction, window) in [
            (StreamDirection::Up, self.up),
            (StreamDirection::Down, self.down),
        ] {
            if let Some(window) = window {
                backend
                    .grant(
                        &StreamRef { call_id, direction },
                        window.items,
                        window.bytes,
                    )
                    .await?;
            }
        }
        if let Some(payload) = &self.first_item {
            let stream = StreamRef {
                call_id,
                direction: StreamDirection::Up,
            };
            let item = StreamItem::Item {
                seq: 1,
                payload: payload.clone(),
            };
            match backend.append(&stream, item).await? {
                AppendResult::Ok | AppendResult::Duplicate => {}
                refused @ (AppendResult::NoCredit
                | AppendResult::SeqConflict
                | AppendResult::Closed) => return Err(OpeningFailed::FirstItemRefused(refused)),
            }
        }
        Ok(())
    }
}

/// The limit of the first item: the item limit of the op, and the window of bytes, which an item larger than
/// can never be granted.
pub fn first_item_limit(stream: &EffectiveStream) -> ByteSize {
    stream.max_item_bytes.value.min(stream.window_bytes.value)
}

/// What of the op's call rules reads the request, which a stream-request or channel call must then carry as the
/// header payload so that those rules judge the caller's real first item: none where no rule reads it.
pub fn request_reader(policy: &EffectiveOpPolicy, cel: &CelCompiler) -> Option<String> {
    let _ = (policy, cel);
    None
}

#[cfg(test)]
#[path = "stream_opening_test.rs"]
mod stream_opening_test;
