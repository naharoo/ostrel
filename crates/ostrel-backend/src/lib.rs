//! The Backend port: its trait, types, capabilities, clock, and the conformance suite every Backend must pass.

mod backend;
mod clock;
#[cfg(feature = "conformance")]
pub mod conformance;
mod error;
pub mod types;

pub use backend::Backend;
pub use clock::{Clock, ManualClock, ManualClockError, SystemClock};
pub use error::{BackendError, BoxError, Result};
