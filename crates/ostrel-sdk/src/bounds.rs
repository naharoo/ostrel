//! The bounds of a client's connections and of the attempts it makes on them, which a caller may change.

use std::time::Duration;

/// How long a client waits for a node, and the largest message it takes from one. The defaults are what the
/// protocol of a client has always used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Bounds {
    /// How long one attempt to connect to a node may take.
    pub connect: Duration,
    /// How long one attempt to open a stream on a call a node accepted, to open a `Session`, or to begin an
    /// `Invoke`, a `Cancel` or a `GetCall` may take before its connection is given up. A call's own deadline
    /// shortens it for a call's `Invoke`.
    pub attempt: Duration,
    /// How long the first attempt to open a Responder's `Session` may take, and the first after one a node
    /// answered; each one after an attempt no node answered waits twice as long as the one before.
    pub session_open_start: Duration,
    /// The longest an attempt to open a `Session` waits, whatever the attempts before it.
    pub session_open_cap: Duration,
    /// The largest message the client decodes from a node: the node's `max_message_bytes` default.
    pub max_decoding_message_bytes: usize,
}

impl Bounds {
    pub const DEFAULT_CONNECT: Duration = Duration::from_secs(10);
    pub const DEFAULT_ATTEMPT: Duration = Duration::from_secs(10);
    pub const DEFAULT_SESSION_OPEN_START: Duration = Duration::from_secs(2);
    pub const DEFAULT_SESSION_OPEN_CAP: Duration = Duration::from_secs(10);
    pub const DEFAULT_MAX_DECODING_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

    #[must_use]
    pub fn connect(self, connect: Duration) -> Self {
        Self { connect, ..self }
    }

    #[must_use]
    pub fn attempt(self, attempt: Duration) -> Self {
        Self { attempt, ..self }
    }

    #[must_use]
    pub fn session_open(self, start: Duration, cap: Duration) -> Self {
        Self {
            session_open_start: start,
            session_open_cap: cap,
            ..self
        }
    }

    #[must_use]
    pub fn max_decoding_message_bytes(self, max_decoding_message_bytes: usize) -> Self {
        Self {
            max_decoding_message_bytes,
            ..self
        }
    }
}

/// Why a set of bounds cannot hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BoundsError {
    #[error("the {bound} bound is nothing: a client would give up before it began")]
    Nothing { bound: &'static str },
    #[error(
        "the first attempt to open a Session may wait {start:?}, longer than the {cap:?} no attempt waits more than"
    )]
    OpeningAboveItsCap { start: Duration, cap: Duration },
}

impl Bounds {
    /// Whether the bounds can hold: every wait is above nothing, the decoding limit takes a message, and the first
    /// attempt to open a Session does not wait longer than the cap of every attempt.
    pub fn check(&self) -> Result<(), BoundsError> {
        for (bound, wait) in [
            ("connect", self.connect),
            ("attempt", self.attempt),
            ("session opening start", self.session_open_start),
            ("session opening cap", self.session_open_cap),
        ] {
            if wait.is_zero() {
                return Err(BoundsError::Nothing { bound });
            }
        }
        if self.max_decoding_message_bytes == 0 {
            return Err(BoundsError::Nothing {
                bound: "decoding limit",
            });
        }
        if self.session_open_start > self.session_open_cap {
            return Err(BoundsError::OpeningAboveItsCap {
                start: self.session_open_start,
                cap: self.session_open_cap,
            });
        }
        Ok(())
    }
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            connect: Self::DEFAULT_CONNECT,
            attempt: Self::DEFAULT_ATTEMPT,
            session_open_start: Self::DEFAULT_SESSION_OPEN_START,
            session_open_cap: Self::DEFAULT_SESSION_OPEN_CAP,
            max_decoding_message_bytes: Self::DEFAULT_MAX_DECODING_MESSAGE_BYTES,
        }
    }
}

#[cfg(test)]
#[path = "bounds_test.rs"]
mod bounds_test;
