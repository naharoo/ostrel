//! What a caller may still send on the channel `up` of a streaming call: the items and bytes the node granted
//! and the caller has not used.

/// The unused part of the grant of `up`, in items and in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Credit {
    items: u64,
    bytes: u64,
}

impl Credit {
    pub(crate) fn new(items: u32, bytes: u64) -> Self {
        Self {
            items: u64::from(items),
            bytes,
        }
    }

    /// Adds what the node granted, saturating.
    pub(crate) fn add(&mut self, items: u32, bytes: u64) {
        self.items = self.items.saturating_add(u64::from(items));
        self.bytes = self.bytes.saturating_add(bytes);
    }

    /// Uses one item of `length` bytes if the credit covers both, and leaves the credit as it was if not.
    pub(crate) fn try_take(&mut self, length: u64) -> bool {
        if self.items == 0 || self.bytes < length {
            return false;
        }
        self.items -= 1;
        self.bytes -= length;
        true
    }
}

#[cfg(test)]
#[path = "stream_credit_test.rs"]
mod stream_credit_test;
