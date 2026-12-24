use std::sync::Arc;

use ostrel_backend::types::{Channel, EventStream};
use ostrel_backend::{BackendError, Result};

pub(crate) struct Hub;

impl Hub {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self)
    }

    pub(crate) fn subscribe(&self, _channels: &[Channel]) -> Result<EventStream> {
        Err(BackendError::Invalid {
            detail: String::new(),
        })
    }

    pub(crate) fn unsubscribe(&self, _channels: &[Channel]) -> Result<()> {
        Err(BackendError::Invalid {
            detail: String::new(),
        })
    }

    pub(crate) fn receive(&self, _notice: &str) {}

    pub(crate) fn connection_lost(&self, _index: usize) {}

    pub(crate) fn connection_restored(&self, _index: usize) {}

    pub(crate) fn open_subscriptions(&self) -> usize {
        0
    }
}

#[cfg(test)]
#[path = "hub_test.rs"]
mod hub_test;
