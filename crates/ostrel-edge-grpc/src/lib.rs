//! The gRPC listener that serves the gateway service.

use std::sync::Arc;
use std::time::SystemTime;

pub mod gateway;
pub mod oauth;

/// Reads the current time; `SystemTime::now` in production.
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;
