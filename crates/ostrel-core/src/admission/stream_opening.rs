//! The opening of a streaming call: the channels its exchange pattern has, what each starts granted, and the
//! first item its header carries.

use bytes::Bytes;
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::types::{AppendResult, StreamDirection, StreamItem, StreamRef};
use ostrel_backend::{Backend, BackendError};
use ostrel_config::ByteSize;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::group_selection;
use ostrel_registry::op_policy::{EffectiveOpPolicy, EffectiveStream, PolicyField, SourceLayer};

use crate::admission::caller_options::CallOptions;
use crate::payload_seal::SealFailure;
use crate::stream_seal::{ChannelPlace, StreamSealer};

/// A grant of one channel as the Backend keeps it: cumulative, counted from nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub items: u64,
    pub bytes: u64,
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
    first_item: Option<FirstItem>,
}

/// The first item the header carried, with the bytes the caller sent and what the Backend is to hold of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FirstItem {
    charged: u64,
    stored: Bytes,
}

impl FirstItem {
    fn of(plaintext: &[u8]) -> Self {
        Self {
            charged: u64::try_from(plaintext.len()).unwrap_or(u64::MAX),
            stored: Bytes::copy_from_slice(plaintext),
        }
    }
}

impl StreamOpening {
    /// Envelopes the first item the opening appends, as the sealer seals item 1 of `up` of `place`, so that the
    /// Backend holds the envelope and is charged the bytes the caller sent.
    pub async fn seal_first_item(
        &mut self,
        sealer: &StreamSealer<'_>,
        place: &ChannelPlace,
    ) -> Result<(), SealFailure> {
        if let Some(first) = &mut self.first_item {
            first.stored = sealer
                .seal_item(place, StreamDirection::Up, 1, first.stored.clone())
                .await?;
        }
        Ok(())
    }

    /// What the channel the caller sends on starts granted, none for a call that has no such channel.
    pub fn up_window(&self) -> Option<Window> {
        self.up
    }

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
                first_item: first_item.map(FirstItem::of),
            }),
            ExchangePattern::Channel => Some(Self {
                up: Some(window),
                down: Some(down),
                first_item: first_item.map(FirstItem::of),
            }),
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => None,
        }
    }

    /// Whether the opening appends the first item the header carried.
    pub fn appends_a_first_item(&self) -> bool {
        self.first_item.is_some()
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
        if let Some(first) = &self.first_item {
            let stream = StreamRef {
                call_id,
                direction: StreamDirection::Up,
            };
            let item = StreamItem::Item {
                seq: 1,
                payload: first.stored.clone(),
                charged: first.charged,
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
    // Only what a contract sets can name `request`: an expression of the cluster's configuration has no
    // request type to name.
    let from_contract =
        |source: SourceLayer| matches!(source, SourceLayer::Op | SourceLayer::Service);
    if from_contract(policy.authz.call.source)
        && cel.reads_request(policy.authz.call.value.as_str())
    {
        return Some(PolicyField::AuthzCall.path().to_owned());
    }
    if from_contract(policy.group_selection.target.source)
        && policy.group_selection.mode.value == group_selection::Mode::Targeted
        && policy
            .group_selection
            .target
            .value
            .as_ref()
            .is_some_and(|target| cel.reads_request(target.as_str()))
    {
        return Some(PolicyField::GroupSelectionTarget.path().to_owned());
    }
    policy
        .quotas
        .value
        .iter()
        .find(|quota| cel.reads_request(&quota.key))
        .map(|quota| format!("quota `{}`", quota.name))
}

#[cfg(test)]
#[path = "stream_opening_test.rs"]
mod stream_opening_test;
