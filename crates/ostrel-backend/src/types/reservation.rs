use std::time::Duration;

use ostrel_gateway_proto::identifiers::CallId;

use super::calls::Admission;
use super::quota::QuotaTerms;

/// A holder's request to take a place under a quota on the shard that enforces it, before the shard that holds the
/// holder's call admits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaReservation {
    pub terms: QuotaTerms,
    /// The call the place is taken for; asking again with the same holder attaches to the place it holds.
    pub holder: CallId,
    /// How long the place is held while nobody confirms it, read on the clock of the shard that enforces the quota.
    pub lease: Duration,
}

/// What a [`QuotaReservation`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reserved {
    /// The holder has its place, new or already held.
    Taken,
    /// The quota has no place for the holder; nothing was taken.
    Refused {
        /// How long until a rate quota admits the holder; zero for a concurrency quota.
        retry_after: Duration,
        /// The holders whose places are confirmed, which only the end of their calls frees: the caller asks
        /// whether those calls still hold their slots and releases the places of those that do not.
        confirmed_holders: Vec<CallId>,
        /// The holders whose lease has lapsed without a confirmation. The shard never frees such a place by
        /// itself: the caller confirms it if the holder's call exists and releases it if it does not, so that a
        /// call whose admission landed but whose confirmation did not keeps its slot.
        lapsed_holders: Vec<CallId>,
    },
}

/// A place a call holds under a concurrency quota the shard enforces for calls of other shards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotHold {
    pub key_hash: [u8; 32],
    pub holder: CallId,
    /// Whether the hold is confirmed and so lasts until the call ends; otherwise it is a reservation, which
    /// lasts until its lease lapses or its caller confirms it.
    pub confirmed: bool,
}

/// What the shard of a call knows of the admission of a call before it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionPeek {
    /// The admission was made, or its answer was kept: this is the answer a repeat of it gets.
    Answered(Admission),
    /// The call claims a key that a call which lives holds, so admitting it attaches to that call or conflicts
    /// with it and takes no slot of a concurrency quota.
    KeyHeld(CallId),
    /// Admitting the call makes a new call.
    Open,
}
