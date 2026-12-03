//! The storage backend port: its trait, types, capabilities, clock, and the conformance suite every backend must pass.

mod backend;
mod clock;
#[cfg(feature = "conformance")]
pub mod conformance;
mod error;
pub mod types;

pub use backend::Backend;
pub use clock::{Clock, ManualClock, ManualClockError, SystemClock, SystemClockError};
pub use error::{BackendError, BoxError, Result};
