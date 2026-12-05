//! Named gates a handler waits at until the test that scripted it lets it through.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;

/// The gates of one responder, shared by its handlers and whoever releases them.
#[derive(Debug, Clone, Default)]
pub struct Gates {
    open: Arc<Mutex<BTreeMap<String, watch::Sender<bool>>>>,
}

impl Gates {
    fn sender(&self, name: &str) -> watch::Sender<bool> {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(name.to_owned())
            .or_insert_with(|| watch::channel(false).0)
            .clone()
    }

    /// Waits until the gate is released, which is at once if it already was.
    pub async fn wait(&self, name: &str) {
        let mut released = self.sender(name).subscribe();
        // The sender is held by the map of this value for as long as any handler can be waiting.
        let _opened = released.wait_for(|open| *open).await;
    }

    /// Lets every handler waiting at the gate through, and every one that comes after.
    pub fn release(&self, name: &str) {
        self.sender(name).send_replace(true);
    }
}

#[cfg(test)]
#[path = "gates_test.rs"]
mod gates_test;
