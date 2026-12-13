//! A value a token carries, as a log line or an error message may show it.

use std::fmt;

/// The most characters of an untrusted value a line shows.
pub const MAX_SHOWN_CHARACTERS: usize = 64;

/// A value taken from a token or its header, which its sender chose: shown quoted and escaped, so that no line
/// break or terminal escape in it can forge a log line, and cut to [`MAX_SHOWN_CHARACTERS`] characters, so that
/// its length is not the sender's to choose. A cut value ends with `…` after its closing quote.
pub struct Untrusted<'a>(&'a str);

impl<'a> Untrusted<'a> {
    pub fn new(value: &'a str) -> Self {
        Self(value)
    }
}

impl fmt::Debug for Untrusted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut characters = self.0.chars();
        let shown: String = characters.by_ref().take(MAX_SHOWN_CHARACTERS).collect();
        write!(f, "{shown:?}")?;
        if characters.next().is_some() {
            f.write_str("…")?;
        }
        Ok(())
    }
}

impl fmt::Display for Untrusted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[cfg(test)]
#[path = "untrusted_test.rs"]
mod untrusted_test;
