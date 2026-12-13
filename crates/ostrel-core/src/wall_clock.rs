//! The reading of the current time a listener authenticates against.

use std::sync::Arc;
use std::time::SystemTime;

/// Reads the current time; `SystemTime::now` in production.
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;
