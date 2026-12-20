//! The optional features of the Gateway protocol that a node's rules read from what a client lists.

use std::fmt;

use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

/// The name of the capability that makes a client able to be served a streaming exchange pattern.
pub const STREAMS: &str = "streams";

/// Whether a client lists the `streams` capability, in the `ostrel-capabilities` metadata of a caller's RPC or
/// the `Hello` of a responder's Session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StreamsCapability {
    Listed,
    #[default]
    NotListed,
}

impl StreamsCapability {
    /// `Listed` when the client listed the capability.
    pub fn listed_if(listed: bool) -> Self {
        if listed {
            Self::Listed
        } else {
            Self::NotListed
        }
    }
}

/// A client a streaming exchange pattern is asked of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Party {
    /// The caller of an op.
    Caller,
    /// A responder that registers for an op.
    Responder,
}

/// A streaming exchange pattern asked of a client that does not list the `streams` capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamsNotListed {
    pub party: Party,
    pub exchange_pattern: ExchangePattern,
}

impl fmt::Display for StreamsNotListed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let party = match self.party {
            Party::Caller => "caller",
            Party::Responder => "responder",
        };
        write!(
            f,
            "the {} exchange pattern needs the {party} to list the {STREAMS} capability",
            self.exchange_pattern.as_str_name()
        )
    }
}

/// Whether the client may be served the exchange pattern: a streaming one needs the `streams` capability, and
/// request-response needs none.
pub fn require_streams(
    streams: StreamsCapability,
    party: Party,
    exchange_pattern: ExchangePattern,
) -> Result<(), StreamsNotListed> {
    match (streams, exchange_pattern) {
        (
            StreamsCapability::NotListed,
            ExchangePattern::RequestStream
            | ExchangePattern::StreamRequest
            | ExchangePattern::Channel,
        ) => Err(StreamsNotListed {
            party,
            exchange_pattern,
        }),
        (
            StreamsCapability::Listed,
            ExchangePattern::Unspecified
            | ExchangePattern::RequestResponse
            | ExchangePattern::RequestStream
            | ExchangePattern::StreamRequest
            | ExchangePattern::Channel,
        )
        | (
            StreamsCapability::NotListed,
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse,
        ) => Ok(()),
    }
}

#[cfg(test)]
#[path = "capabilities_test.rs"]
mod capabilities_test;
