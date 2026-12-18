//! The seats of this node a dispatch may claim for in the same Backend step that queues the call.

use std::time::Duration;

use crate::local_seats::LocalSeats;

/// The seats of a node and the lease its claims for them are made under.
#[derive(Clone, Copy)]
pub(super) struct LocalDispatch<'a> {
    pub(super) seats: &'a LocalSeats,
    pub(super) lease_ttl: Duration,
}

#[cfg(test)]
#[path = "local_dispatch_test.rs"]
mod local_dispatch_test;
