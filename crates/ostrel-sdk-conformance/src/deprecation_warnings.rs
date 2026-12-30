//! The warnings an SDK logs through `tracing` that say the node serves its release as deprecated, counted for the
//! `warned` command of a driver.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// A subscriber that keeps nothing but the number of events of the SDK at `WARN` or above whose message says
/// `deprecated`: an event of another crate, such as a transport, is no business of the SDK's.
#[derive(Debug, Clone, Default)]
pub struct DeprecationWarnings {
    count: Arc<AtomicU64>,
}

impl DeprecationWarnings {
    /// The number of deprecation warnings logged since this subscriber was made.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.count.load(Ordering::SeqCst)
    }
}

const SDK_TARGET: &str = "ostrel_sdk";

fn is_sdk(target: &str) -> bool {
    target == SDK_TARGET || target.starts_with("ostrel_sdk::")
}

struct SaysDeprecated(bool);

impl Visit for SaysDeprecated {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" && format!("{value:?}").contains("deprecated") {
            self.0 = true;
        }
    }
}

impl Subscriber for DeprecationWarnings {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= Level::WARN
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        if !is_sdk(event.metadata().target()) {
            return;
        }
        let mut says = SaysDeprecated(false);
        event.record(&mut says);
        if says.0 {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[cfg(test)]
#[path = "deprecation_warnings_test.rs"]
mod deprecation_warnings_test;
