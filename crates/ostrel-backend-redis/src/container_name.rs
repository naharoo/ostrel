//! The names of the containers the Redis tests start, shared by the unit tests and the integration tests. A
//! container started without a name gets one from Docker's generator, and a generated name whose network endpoint
//! a container removed a moment before has not yet released makes the start fail; a name made of the process and
//! a counter is never given twice.

use std::sync::atomic::{AtomicU64, Ordering};

static STARTED: AtomicU64 = AtomicU64::new(0);

/// A name for a container that serves `role`, unique to this invocation of the test binary and to this call.
pub(crate) fn unique(role: &str) -> String {
    format!(
        "ostrel-redis-tests-{role}-{}-{}",
        std::process::id(),
        STARTED.fetch_add(1, Ordering::Relaxed)
    )
}
