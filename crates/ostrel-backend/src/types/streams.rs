use bytes::Bytes;
use ostrel_gateway_proto::identifiers::CallId;

/// One stream channel of a streaming call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StreamRef {
    pub call_id: CallId,
    pub direction: StreamDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamDirection {
    /// Caller to responder.
    Up,
    /// Responder to caller.
    Down,
}

/// An entry of a stream channel, numbered by a contiguous `seq` starting at 1. The `End` marker of a half-close
/// takes the next `seq` and needs no credit. An item is charged the `charged` bytes it says, the size the caller
/// and the Responder see, and not the length of its payload, which an envelope makes longer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamItem {
    Item {
        seq: u64,
        payload: Bytes,
        charged: u64,
    },
    End {
        seq: u64,
    },
}

/// Grants are cumulative: the receiver accepts items up to `granted_seq` and up to `granted_bytes` in total.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamState {
    pub granted_seq: u64,
    pub granted_bytes: u64,
    pub last_seq: u64,
    pub cum_bytes: u64,
    pub closed: bool,
    pub call_terminal: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendResult {
    Ok,
    /// The same `seq` with the same payload was appended before.
    Duplicate,
    NoCredit,
    SeqConflict,
    Closed,
}
