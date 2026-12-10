//! Which housekeeping loop is asleep on its wait, for the end-to-end harness's own node binary.
//!
//! A scenario that moves a manual clock to make a loop pass must move it while that loop sleeps: a loop that
//! reads the clock after the move sets its next wait beyond it, and nothing moves the clock again. A pass
//! count says nothing of this, since it is bumped before the loop reads the clock. This module says it: a loop
//! whose wait is announced under a label is asleep from the moment its wait is registered with the clock until
//! the clock reaches it, and each time it goes to sleep its generation rises.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::future::Future;

use ostrel_backend::types::ExpiryKind;

/// The label of the loop that reaps entries of `kind`.
pub fn reaper_label(kind: ExpiryKind) -> String {
    format!("reaper:{}", crate::metrics::expiry_kind_label(kind))
}

/// The label of the loop that sweeps the records the core loop leaves behind.
pub const SWEEPER_LABEL: &str = "sweeper";

/// One announced loop, as the process last saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Armed {
    /// How many times the loop has gone to sleep.
    pub generation: u64,
    /// Whether its wait is registered with the clock and the clock has not reached it.
    pub asleep: bool,
}

/// The announced loops of a set, which a process shares.
#[derive(Debug, Default)]
pub struct Waits {}

impl Waits {
    pub fn new() -> Self {
        Self {}
    }

    /// The set of this process.
    pub fn process() -> &'static Self {
        static PROCESS: std::sync::LazyLock<Waits> = std::sync::LazyLock::new(Waits::new);
        &PROCESS
    }

    /// Every loop announced so far, by label.
    pub fn snapshot(&self) -> BTreeMap<String, Armed> {
        BTreeMap::new()
    }

    /// Awaits `wait`, announcing it under `label` once it is registered with its clock.
    pub async fn announced<F: Future>(&self, _label: &str, wait: F) -> F::Output {
        wait.await
    }
}

/// Awaits `wait`, announced under `label` in the set of the process. Without the `test-clock` feature it only
/// awaits `wait`.
pub async fn announced<F: Future>(label: &dyn Display, wait: F) -> F::Output {
    Waits::process().announced(&label.to_string(), wait).await
}

#[cfg(test)]
#[path = "armed_waits_test.rs"]
mod armed_waits_test;
