//! Counts the streams a client opens on an HTTP/2 connection by reading its bytes as they cross a relay.

/// The bytes of the connection preface that open a client's side of the connection.
pub const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// The type of the frame that opens a stream.
pub const HEADERS: u8 = 0x1;

/// How many streams a client has opened so far, from the bytes it wrote.
#[derive(Debug, Default)]
pub struct StreamsOpened {
    opened: usize,
}

impl StreamsOpened {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the next bytes the client wrote, wherever a read of the connection happened to split them.
    pub fn feed(&mut self, _bytes: &[u8]) {}

    /// The `HEADERS` frames read so far, each of which opens a stream.
    #[must_use]
    pub fn opened(&self) -> usize {
        self.opened
    }
}

#[cfg(test)]
#[path = "h2_streams_test.rs"]
mod h2_streams_test;
