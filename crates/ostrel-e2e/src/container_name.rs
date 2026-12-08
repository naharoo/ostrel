//! The names of the containers the harness starts. A container started without a name gets one from Docker's
//! generator, and a generated name whose network endpoint a container removed a moment before has not yet
//! released makes the start fail; a name made of the process and a counter is never given twice.

use std::sync::atomic::{AtomicU64, Ordering};

static STARTED: AtomicU64 = AtomicU64::new(0);

/// A name for a container that serves `role`, unique to this invocation of the test binary and to this call.
pub fn unique(role: &str) -> String {
    format!(
        "ostrel-e2e-{role}-{}-{}",
        std::process::id(),
        STARTED.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
#[path = "container_name_test.rs"]
mod container_name_test;
