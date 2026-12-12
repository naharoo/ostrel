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
        let _ = (items, bytes);
    }

    /// Uses one item of `length` bytes if the credit covers both, and leaves the credit as it was if not.
    pub(crate) fn try_take(&mut self, length: u64) -> bool {
        let _ = length;
        false
    }
}

#[cfg(test)]
#[path = "stream_credit_test.rs"]
mod stream_credit_test;
