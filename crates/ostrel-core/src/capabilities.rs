//! The optional features of the Gateway protocol that a node's rules read from what a client lists.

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

#[cfg(test)]
#[path = "capabilities_test.rs"]
mod capabilities_test;
