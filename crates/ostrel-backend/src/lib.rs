//! The Backend port: its trait, types, capabilities, clock, and the conformance suite every Backend must pass.

mod backend;
mod clock;
#[cfg(feature = "conformance")]
pub mod conformance;
mod error;
mod layout;
mod shardable;
mod sharded;
mod slot_map;
pub mod types;

pub use backend::{Backend, CLAIM_PASS_BOUND, CLAIM_REPLAY_WINDOW};
pub use clock::{
    Clock, ManualClock, ManualClockError, Sleep, SystemClock, instant_after, system_time, wait_on,
};
pub use error::{BackendError, BoxError, Result};
pub use layout::{LAYOUT_VERSION, LayoutCheckError, check_layout};
pub use shardable::ShardableBackend;
pub use sharded::{
    LockRetry, RESERVATION_LEASE, ShardUnanswered, ShardedBackend, ShardedBackendError,
};
pub use slot_map::{ShardCount, ShardIndex, SlotMap, SlotMapError};
