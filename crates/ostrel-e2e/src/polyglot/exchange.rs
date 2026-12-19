//! The exchanges of the matrix: an Exchange Pattern under the Dispatch it is called with, the op of the
//! example contract that has it, and what the call sends.

use std::fmt;

use ostrel_contract_fixtures::example_contract::{Feed, Notices, Orders};

/// The order id of the request-response exchange, which comes back with the responder's SDK name.
pub const ORDER_ID: &str = "matrix-1";
/// The sku of the request-response exchange.
pub const SKU: &str = "matrix-sku";
/// The quantity of the request-response exchange.
pub const QUANTITY: u32 = 1;
/// How many items the request-stream exchange asks its responder for.
pub const WATCHED_ITEMS: u32 = 3;
/// How many items the stream-request exchange sends before it half-closes.
pub const SENT_ITEMS: u32 = 3;
/// The statuses the channel exchange sends, which the responder answers in upper case.
pub const CHATTED: [&str; 2] = ["a", "b"];
/// The value the Broadcast exchange sends; every branch answers it raised by one.
pub const ANNOUNCED: u32 = 7;

/// One exchange of the matrix: an Exchange Pattern, under the Dispatch the op is called with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Exchange {
    /// Request-response, dispatched to one group.
    RequestResponse,
    RequestStream,
    StreamRequest,
    Channel,
    /// Request-response, dispatched to every group of the membership.
    Broadcast,
}

impl Exchange {
    pub const ALL: [Self; 5] = [
        Self::RequestResponse,
        Self::RequestStream,
        Self::StreamRequest,
        Self::Channel,
        Self::Broadcast,
    ];

    /// The op of the example contract this exchange is called through.
    pub fn op(self) -> &'static str {
        match self {
            Self::RequestResponse => Orders::CREATE,
            Self::RequestStream => Feed::WATCH,
            Self::StreamRequest => Feed::SYNC,
            Self::Channel => Feed::CHAT,
            Self::Broadcast => Notices::ANNOUNCE,
        }
    }

    /// The word a caller fixture is asked for this exchange by.
    pub fn slug(self) -> &'static str {
        match self {
            Self::RequestResponse => "request-response",
            Self::RequestStream => "request-stream",
            Self::StreamRequest => "stream-request",
            Self::Channel => "channel",
            Self::Broadcast => "broadcast",
        }
    }

    /// The exchange `word` names.
    pub fn read(word: &str) -> Result<Self, UnknownExchange> {
        Self::ALL
            .into_iter()
            .find(|exchange| exchange.slug() == word)
            .ok_or_else(|| UnknownExchange(word.to_owned()))
    }
}

impl fmt::Display for Exchange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.slug())
    }
}

/// A word that names no exchange of the matrix.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is no exchange of the matrix")]
pub struct UnknownExchange(pub String);

#[cfg(test)]
#[path = "exchange_test.rs"]
mod exchange_test;
