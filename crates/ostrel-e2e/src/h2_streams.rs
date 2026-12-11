//! Counts the streams a client opens on an HTTP/2 connection by reading its bytes as they cross a relay.

/// The bytes of the connection preface that open a client's side of the connection.
pub const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// The type of the frame that opens a stream.
pub const HEADERS: u8 = 0x1;

/// The bytes in the header of every frame.
const FRAME_HEADER: usize = 9;

/// How many streams a client has opened so far, from the bytes it wrote.
#[derive(Debug)]
pub struct StreamsOpened {
    preface_left: usize,
    header: Vec<u8>,
    payload_left: usize,
    opened: usize,
}

impl Default for StreamsOpened {
    fn default() -> Self {
        Self {
            preface_left: PREFACE.len(),
            header: Vec::with_capacity(FRAME_HEADER),
            payload_left: 0,
            opened: 0,
        }
    }
}

/// The first `count` bytes of `bytes` and what follows them.
fn take(bytes: &[u8], count: usize) -> (&[u8], &[u8]) {
    bytes.split_at_checked(count).unwrap_or((bytes, &[]))
}

impl StreamsOpened {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the next bytes the client wrote, wherever a read of the connection happened to split them.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            if self.preface_left > 0 {
                let (taken, tail) = take(rest, self.preface_left);
                self.preface_left -= taken.len();
                rest = tail;
            } else if self.payload_left > 0 {
                let (taken, tail) = take(rest, self.payload_left);
                self.payload_left -= taken.len();
                rest = tail;
            } else {
                let (taken, tail) = take(rest, FRAME_HEADER - self.header.len());
                self.header.extend_from_slice(taken);
                rest = tail;
                if self.header.len() == FRAME_HEADER {
                    self.read_header();
                }
            }
        }
    }

    fn read_header(&mut self) {
        let length = self
            .header
            .iter()
            .take(3)
            .fold(0_usize, |length, byte| length * 256 + usize::from(*byte));
        if self.header.get(3) == Some(&HEADERS) {
            self.opened += 1;
        }
        self.payload_left = length;
        self.header.clear();
    }

    /// The `HEADERS` frames read so far, each of which opens a stream.
    #[must_use]
    pub fn opened(&self) -> usize {
        self.opened
    }
}

#[cfg(test)]
#[path = "h2_streams_test.rs"]
mod h2_streams_test;
