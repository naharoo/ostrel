use std::fmt;

use bytes::Bytes;

/// The raw user token of a call whose op forwards it, kept on the call record until the call is terminal.
///
/// Its `Debug` output is redacted, and it has no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct ForwardedToken(Bytes);

impl ForwardedToken {
    pub fn new(token: Bytes) -> Self {
        Self(token)
    }

    pub fn expose(&self) -> &Bytes {
        &self.0
    }
}

impl fmt::Debug for ForwardedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ForwardedToken(<redacted>)")
    }
}

#[cfg(test)]
#[path = "forwarded_token_test.rs"]
mod forwarded_token_test;
