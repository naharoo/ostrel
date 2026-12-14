//! The drain of a node, as the call streams it still serves see it.

use tokio::sync::watch;

/// The switch that drains a node's call streams: every stream it still serves is moved elsewhere.
pub struct Drain {
    draining: watch::Sender<bool>,
}

/// The drain as one call stream watches it.
#[derive(Clone)]
pub struct DrainSignal {
    draining: watch::Receiver<bool>,
}

impl Drain {
    pub fn new() -> Self {
        Self {
            draining: watch::Sender::new(false),
        }
    }

    /// The signal a call stream watches. A stream that opens after the drain started sees it at once.
    pub fn signal(&self) -> DrainSignal {
        DrainSignal {
            draining: self.draining.subscribe(),
        }
    }

    /// Drains the node's call streams. Draining twice drains once.
    pub fn start(&self) {
        self.draining.send_replace(true);
    }
}

impl Default for Drain {
    fn default() -> Self {
        Self::new()
    }
}

impl DrainSignal {
    /// Whether the node drains now. A node whose switch is gone is gone with it, as it is for [`Self::drained`].
    pub(crate) fn is_draining(&self) -> bool {
        *self.draining.borrow() || self.draining.has_changed().is_err()
    }

    /// Resolves once the node drains. A node whose switch is gone is gone with it, so its streams move too.
    pub async fn drained(&mut self) {
        while !*self.draining.borrow_and_update() {
            if self.draining.changed().await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
#[path = "drain_test.rs"]
mod drain_test;
