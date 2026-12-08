//! The in-memory waiters of the node that admitted a waiting call.

use ostrel_proto::identifiers::{CallId, OpId};

use super::Dispatcher;

/// The waiters one node holds, up to a cap.
pub struct Waiters {
    cap: usize,
}

impl Waiters {
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self { cap }
    }

    #[must_use]
    pub fn cap(&self) -> usize {
        self.cap
    }

    #[must_use]
    pub fn len(&self) -> usize {
        0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        true
    }

    #[must_use]
    pub fn holds(&self, _call_id: &CallId) -> bool {
        false
    }
}

impl<'a> Dispatcher<'a> {
    #[must_use]
    pub fn holding(self, _waiters: &'a Waiters) -> Self {
        self
    }

    pub async fn membership_changed(&self, _op: &OpId) {}

    pub async fn renew_waiters(&self) {}
}

#[cfg(test)]
#[path = "waiters_test.rs"]
mod waiters_test;
