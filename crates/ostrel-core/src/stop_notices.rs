//! The cancels of its attempts that a node's Backend subscription hands to the node's Sessions.

use std::time::Duration;

use ostrel_backend::types::{Channel, Event};
use ostrel_backend::{Backend, BackendError, Clock};
use ostrel_proto::identifiers::{AttemptRef, NodeId};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::node_clock::instant_after;

/// How many notices an inbox holds before it drops the oldest. A Session that fell behind still has the
/// answer of its next heartbeat, so a notice is only ever a hint.
pub const NOTICE_CAPACITY: usize = 256;

/// An attempt of this node was stopped, and the reason the Backend recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopNotice {
    pub attempt: AttemptRef,
    pub reason: String,
}

/// The notices of one node: its listener publishes them and every Session listens. A Session ignores the
/// notice of an attempt it does not hold, and nothing a Session does can slow the listener.
#[derive(Debug, Clone)]
pub struct StopNotices {
    sender: broadcast::Sender<StopNotice>,
}

impl Default for StopNotices {
    fn default() -> Self {
        Self::new()
    }
}

impl StopNotices {
    pub fn new() -> Self {
        Self {
            sender: broadcast::channel(NOTICE_CAPACITY).0,
        }
    }

    /// An inbox of the notices published from now on.
    pub fn listen(&self) -> StopInbox {
        StopInbox {
            receiver: self.sender.subscribe(),
        }
    }

    /// Hands a notice to every inbox open now.
    pub fn publish(&self, notice: StopNotice) {
        // No receiver means no Session is open on this node, which has nobody to tell.
        let _undelivered = self.sender.send(notice);
    }
}

/// What one Session hears of the stops of its node's attempts.
#[derive(Debug)]
pub struct StopInbox {
    receiver: broadcast::Receiver<StopNotice>,
}

impl StopInbox {
    /// The next notice, or `None` once the node no longer publishes any. Notices lost to a slow inbox are
    /// skipped: the next heartbeat answers what they said.
    pub async fn next(&mut self) -> Option<StopNotice> {
        loop {
            match self.receiver.recv().await {
                Ok(notice) => return Some(notice),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

/// Publishes the cancels the Backend sends to this node, for as long as the future runs. A subscription the
/// Backend refuses or ends is made again after `retry_after` on `clock`, so a missed cancel costs only the time
/// until the heartbeat answers it. When the wait would end past the largest time there is, the follower ends.
pub async fn follow_stops(
    backend: &dyn Backend,
    clock: &dyn Clock,
    node_id: NodeId,
    notices: &StopNotices,
    retry_after: Duration,
) {
    loop {
        match backend.subscribe(&[Channel::Node(node_id)]).await {
            Ok(mut events) => {
                while let Some(event) =
                    std::future::poll_fn(|context| events.as_mut().poll_next(context)).await
                {
                    if let Event::CancelAttempt { attempt, reason } = event {
                        notices.publish(StopNotice { attempt, reason });
                    }
                }
                tracing::warn!(
                    "the cancels this node's attempts receive stopped arriving; subscribing again"
                );
            }
            Err(error) => log_refused(&error),
        }
        match instant_after(clock.now(), retry_after) {
            Some(retry_at) => clock.sleep_until(retry_at).await,
            None => {
                tracing::error!(
                    ?retry_after,
                    "this node stopped following the cancels of its attempts: the wait before subscribing again would end past the largest time there is; the heartbeat answers them from now on"
                );
                return;
            }
        }
    }
}

fn log_refused(error: &BackendError) {
    tracing::warn!(%error, "the cancels of this node's attempts could not be subscribed to; the heartbeat answers them");
}

#[cfg(test)]
#[path = "stop_notices_test.rs"]
mod stop_notices_test;
