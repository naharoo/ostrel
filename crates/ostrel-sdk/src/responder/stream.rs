//! The streaming attempts of a responder: what an invocation of a stream says about its channels, and the
//! ends a handler reads its caller's items from and writes its own to.

use ostrel_proto::ostrel::gateway::v1::ExchangePattern;

/// The exchange pattern of a streaming op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    RequestStream,
    StreamRequest,
    Channel,
}

impl StreamKind {
    /// The kind a node names with `pattern`, and none for a pattern that is no stream.
    pub(crate) fn of(pattern: ExchangePattern) -> Option<Self> {
        match pattern {
            ExchangePattern::RequestStream => Some(Self::RequestStream),
            ExchangePattern::StreamRequest => Some(Self::StreamRequest),
            ExchangePattern::Channel => Some(Self::Channel),
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => None,
        }
    }
}

/// What an invocation of a streaming op tells the responder about its channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamStart {
    pub(crate) kind: StreamKind,
    /// Whether the call's first item travelled in the invocation, which is then item 1 of `up`.
    pub(crate) first_item_carried: bool,
    /// The grant of `down` in items and in bytes.
    pub(crate) credits: u32,
    pub(crate) credit_bytes: u64,
}

#[cfg(test)]
#[path = "stream_test.rs"]
mod stream_test;
