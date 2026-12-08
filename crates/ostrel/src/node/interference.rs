//! What an end-to-end scenario can do to the Backend of a node it started: drop a notification that reached the
//! node, and hold a Backend call so that it is never applied.
//!
//! Only a binary that links this crate with the `chaos` feature and calls [`install`] ever interferes: the
//! `ostrel` binary calls nothing here, no config key or environment variable reaches it, and a build without the
//! feature has no way to install one, so the two hooks it leaves in the Backend answer "deliver" and "do not hold".

use std::sync::Arc;

use ostrel_backend::types::{Event, EventStream};

/// What happens to the traffic between a node and its Backend.
pub trait Interference: Send + Sync {
    /// Whether a notification that reached the node goes on to the parties waiting for it. Notifications are
    /// lossy by design: a party that never hears one finds out at its next poll.
    fn delivers(&self, event: &Event) -> bool;

    /// Whether the call of Backend method `method` is held before it reaches the Backend, so that it never
    /// answers. The node it holds a call of is then killed by the scenario, as a node dies mid-step.
    fn holds(&self, method: &'static str) -> bool;
}

#[cfg(feature = "chaos")]
static INSTALLED: std::sync::RwLock<Option<Arc<dyn Interference>>> = std::sync::RwLock::new(None);

/// Makes every node of this process interfere as `interference` says, from now on.
#[cfg(feature = "chaos")]
pub fn install(interference: Arc<dyn Interference>) {
    *INSTALLED
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(interference);
}

/// Ends the interference of every node of this process.
#[cfg(feature = "chaos")]
pub fn uninstall() {
    *INSTALLED
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

#[cfg(feature = "chaos")]
fn installed() -> Option<Arc<dyn Interference>> {
    INSTALLED
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(not(feature = "chaos"))]
fn installed() -> Option<Arc<dyn Interference>> {
    None
}

/// `events`, without the notifications the installed interference drops.
pub(super) fn subscribed(events: EventStream) -> EventStream {
    use futures_util::StreamExt as _;

    match installed() {
        Some(interference) => {
            Box::pin(events.filter(move |event| std::future::ready(interference.delivers(event))))
        }
        None => events,
    }
}

/// Returns at once, or never when the installed interference holds the call of `method`.
pub(super) async fn held(method: &'static str) {
    if installed().is_some_and(|interference| interference.holds(method)) {
        std::future::pending::<()>().await;
    }
}
