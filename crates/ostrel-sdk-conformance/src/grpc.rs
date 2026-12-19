//! The framing of a gRPC message on an HTTP/2 stream: one byte of compression flag, four of length, the message.

use bytes::{Bytes, BytesMut};

/// The largest message the scripted node reads, the listener default of a node.
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

/// What a peer wrote that gRPC does not allow, or the scripted node does not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GrpcError {
    #[error("a message was compressed, which no scenario negotiates")]
    Compressed,
    #[error("a message of {length} bytes passes the {MAX_MESSAGE_BYTES} the node reads")]
    TooLarge { length: usize },
}

/// `message` with its gRPC prefix.
pub fn frame(message: &[u8]) -> Bytes {
    let _ = message;
    Bytes::new()
}

/// Cuts the data of a stream into the messages it carries.
#[derive(Debug, Default)]
pub struct Decoder {
    buffer: BytesMut,
}

impl Decoder {
    /// Takes the next chunk of the stream and answers every message it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Bytes>, GrpcError> {
        let _ = (&mut self.buffer, chunk);
        Ok(Vec::new())
    }

    /// Whether the stream stopped between two messages, which is how a well-formed one ends.
    pub fn is_between_messages(&self) -> bool {
        false
    }
}

#[cfg(test)]
#[path = "grpc_test.rs"]
mod grpc_test;
