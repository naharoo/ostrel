//! The framing of a gRPC message on an HTTP/2 stream: one byte of compression flag, four of length, the message.

use bytes::{Buf as _, BufMut as _, Bytes, BytesMut};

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
    let mut framed = BytesMut::with_capacity(PREFIX_BYTES + message.len());
    framed.put_u8(0);
    framed.put_u32(u32::try_from(message.len()).unwrap_or(u32::MAX));
    framed.extend_from_slice(message);
    framed.freeze()
}

const PREFIX_BYTES: usize = 5;

/// Cuts the data of a stream into the messages it carries.
#[derive(Debug, Default)]
pub struct Decoder {
    buffer: BytesMut,
}

impl Decoder {
    /// Takes the next chunk of the stream and answers every message it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Bytes>, GrpcError> {
        self.buffer.extend_from_slice(chunk);
        let mut messages = Vec::new();
        while let Some((flag, length)) = self.prefix() {
            if flag != 0 {
                return Err(GrpcError::Compressed);
            }
            if length > MAX_MESSAGE_BYTES {
                return Err(GrpcError::TooLarge { length });
            }
            if self.buffer.len() < PREFIX_BYTES + length {
                break;
            }
            self.buffer.advance(PREFIX_BYTES);
            messages.push(self.buffer.split_to(length).freeze());
        }
        Ok(messages)
    }

    /// Whether the stream stopped between two messages, which is how a well-formed one ends.
    pub fn is_between_messages(&self) -> bool {
        self.buffer.is_empty()
    }

    fn prefix(&self) -> Option<(u8, usize)> {
        let prefix = self.buffer.get(..PREFIX_BYTES)?;
        let (flag, length) = prefix.split_first()?;
        let length = u32::from_be_bytes(length.try_into().ok()?);
        Some((*flag, usize::try_from(length).ok()?))
    }
}

#[cfg(test)]
#[path = "grpc_test.rs"]
mod grpc_test;
