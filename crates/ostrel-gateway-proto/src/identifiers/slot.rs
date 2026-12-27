use std::fmt;

use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::CallId;

/// How many slots there are: the unit a call is placed in and a shard holds a range of.
pub const SLOT_COUNT: u16 = 1 << SLOT_BITS;

const SLOT_BITS: u32 = 10;
const SLOT_MASK: u16 = SLOT_COUNT - 1;
const SLOT_HIGH_BITS_MASK: u8 = 0b11;
const SLOT_HIGH_BYTE: usize = 14;
const SLOT_LOW_BYTE: usize = 15;

/// One of [`SLOT_COUNT`] places a call lives in. A call's slot is fixed by its idempotency key when it has one and
/// by its call id otherwise, and every record of the call is stored where its slot is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Slot(u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SlotError {
    #[error("slot {found} does not exist: slots are numbered below {SLOT_COUNT}")]
    OutOfRange { found: u16 },
}

impl Slot {
    /// The slot whose shard is the home shard, which holds what belongs to no call.
    pub const HOME: Self = Self(0);

    pub fn new(number: u16) -> Result<Self, SlotError> {
        if number >= SLOT_COUNT {
            return Err(SlotError::OutOfRange { found: number });
        }
        Ok(Self(number))
    }

    pub fn get(self) -> u16 {
        self.0
    }

    /// The slot of a key whose SHA-256 is `hash`: its first ten bits.
    pub fn of_key_hash(hash: &[u8; 32]) -> Self {
        Self(u16::from_be_bytes([hash[0], hash[1]]) & SLOT_MASK)
    }

    /// The slot of the key `bytes`, hashed with SHA-256.
    pub fn of_key(bytes: &[u8]) -> Self {
        Self::of_key_hash(&Sha256::digest(bytes).into())
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The slot lives in the last ten bits of the UUID: the low two bits of byte 14 and all of byte 15. A version 7
/// generator fills the random tail from its start with a counter of 42 bits that orders the ids of one millisecond,
/// which ends in byte 12, so the slot bits take none of it and the identifier stays a version 7 UUID that orders by
/// creation time.
impl CallId {
    /// A new identifier, from the system clock, that belongs to `slot`.
    pub fn generate_in(slot: Slot) -> Self {
        Self::generate().with_slot(slot)
    }

    /// This identifier with its slot bits set to `slot`, and nothing else changed.
    #[must_use]
    pub fn with_slot(self, slot: Slot) -> Self {
        let mut bytes = self.as_uuid().into_bytes();
        let [high, low] = slot.0.to_be_bytes();
        bytes[SLOT_HIGH_BYTE] = (bytes[SLOT_HIGH_BYTE] & !SLOT_HIGH_BITS_MASK) | high;
        bytes[SLOT_LOW_BYTE] = low;
        Self::with_uuid(Uuid::from_bytes(bytes))
    }

    /// The slot the identifier was made in, which every parse of its text recovers.
    pub fn slot(&self) -> Slot {
        let bytes = self.as_uuid().into_bytes();
        let high = u16::from(bytes[SLOT_HIGH_BYTE] & SLOT_HIGH_BITS_MASK);
        Slot((high << 8) | u16::from(bytes[SLOT_LOW_BYTE]))
    }
}

#[cfg(test)]
#[path = "slot_test.rs"]
mod slot_test;
