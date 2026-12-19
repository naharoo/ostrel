use std::num::NonZeroU32;
use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::notifications::connection_of;

/// The turns the changes to what the pub/sub connections subscribe to take: one for each connection.
///
/// A change to the channels a connection subscribes to (a subscribe, an unsubscribe, a connection that is opened
/// again and subscribed to all of them) takes the turn of that connection, so the channels Redis delivers on it
/// are always the channels the open subscriptions hold. Connections own disjoint channels, so a change takes the
/// turns of the connections that own the channels it names and no others, and two changes that share no
/// connection are in flight at once.
pub(crate) struct Turns {
    count: NonZeroU32,
    turns: Box<[Arc<Mutex<()>>]>,
}

/// The turns a change holds, given back when it is dropped.
pub(crate) struct Held {
    _turns: Vec<OwnedMutexGuard<()>>,
}

impl Turns {
    pub(crate) fn new(count: NonZeroU32) -> Self {
        Self {
            count,
            turns: (0..count.get())
                .map(|_connection| Arc::new(Mutex::new(())))
                .collect(),
        }
    }

    /// Waits for the turn of every connection that owns one of `names`, which are taken in the order of the
    /// connections so that two changes that name the same connections in other orders cannot wait for each other.
    pub(crate) async fn of_channels(&self, names: &[String]) -> Held {
        let mut owners: Vec<usize> = names
            .iter()
            .map(|name| connection_of(name, self.count))
            .collect();
        owners.sort_unstable();
        owners.dedup();
        let mut held = Vec::with_capacity(owners.len());
        for owner in owners {
            held.push(self.take(owner).await);
        }
        Held { _turns: held }
    }

    /// Waits for the turn of connection `index` alone.
    pub(crate) async fn of_connection(&self, index: usize) -> Held {
        Held {
            _turns: vec![self.take(index).await],
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "a turn is taken for a connection that exists: an index of `connection_of`, or one a task was given for its own connection"
    )]
    async fn take(&self, index: usize) -> OwnedMutexGuard<()> {
        Arc::clone(&self.turns[index]).lock_owned().await
    }
}

#[cfg(test)]
#[path = "turns_test.rs"]
mod turns_test;
