//! What an end-to-end scenario can do to the Backend of a node it started.

use std::sync::Arc;

use ostrel_backend::types::{Event, EventStream};

pub trait Interference: Send + Sync {
    fn delivers(&self, event: &Event) -> bool;

    fn holds(&self, method: &'static str) -> bool;
}

#[cfg(feature = "chaos")]
pub fn install(_interference: Arc<dyn Interference>) {}

#[cfg(feature = "chaos")]
pub fn uninstall() {}

pub(super) fn subscribed(events: EventStream) -> EventStream {
    events
}

pub(super) async fn held(_method: &'static str) {}
