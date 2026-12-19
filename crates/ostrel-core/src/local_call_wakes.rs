//! The wake a node gives its own parties of a call when it records a result for it itself: a hint beside the
//! Backend's notification and the poll, which stay what makes a party converge.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ostrel_gateway_proto::identifiers::CallId;
use tokio::sync::Notify;

/// The parties of this node that wait on a call, by call: each holds a wake for the call it waits on.
#[derive(Default)]
pub struct LocalCallWakes {
    waiting: Mutex<HashMap<CallId, Vec<Arc<Notify>>>>,
}

impl LocalCallWakes {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A wake for a party that waits on `call_id`, which holds its place until it is dropped.
    #[must_use]
    pub fn watching(self: &Arc<Self>, call_id: CallId) -> LocalWake {
        let notify = Arc::new(Notify::new());
        self.waiting()
            .entry(call_id)
            .or_default()
            .push(Arc::clone(&notify));
        LocalWake {
            wakes: Arc::clone(self),
            call_id,
            notify,
        }
    }

    /// This node recorded a result for `call_id`: every party of it that waits here is woken, and one that is
    /// about to wait finds the wake waiting for it.
    pub fn completed(&self, call_id: CallId) {
        if let Some(parties) = self.waiting().get(&call_id) {
            for party in parties {
                party.notify_one();
            }
        }
    }

    /// How many calls have a party waiting here.
    #[cfg(test)]
    fn watched_calls(&self) -> usize {
        self.waiting().len()
    }

    fn waiting(&self) -> MutexGuard<'_, HashMap<CallId, Vec<Arc<Notify>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The place of one party among the wakes of its call.
pub struct LocalWake {
    wakes: Arc<LocalCallWakes>,
    call_id: CallId,
    notify: Arc<Notify>,
}

impl LocalWake {
    /// Resolves once the node completed the call, for each completion once.
    pub async fn woken(&self) {
        self.notify.notified().await;
    }
}

impl Drop for LocalWake {
    fn drop(&mut self) {
        let mut waiting = self.wakes.waiting();
        if let Some(parties) = waiting.get_mut(&self.call_id) {
            parties.retain(|party| !Arc::ptr_eq(party, &self.notify));
            if parties.is_empty() {
                waiting.remove(&self.call_id);
            }
        }
    }
}

#[cfg(test)]
#[path = "local_call_wakes_test.rs"]
mod local_call_wakes_test;
