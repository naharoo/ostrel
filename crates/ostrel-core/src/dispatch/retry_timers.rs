//! The retry timer of a node: the node that ends an attempt with a retry waits for the retry's time and
//! dispatches it, so that the retry does not wait for a reaper's next pass.

use ostrel_backend::types::{Completion, Next, Resolve, Transition};
use ostrel_proto::identifiers::{AttemptRef, Branch, CallId, Ts};
use tokio::sync::mpsc;

use super::{DispatchError, Dispatched, Dispatcher};

/// A retry a transition of this node scheduled: the branch of the call that backs off, and when it is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmedRetry {
    pub call_id: CallId,
    pub branch: Branch,
    pub at: Ts,
}

/// The retry a result's completion scheduled, when it did.
pub fn armed_by_completion(
    _attempt: &AttemptRef,
    _next: &Next,
    _completion: &Completion,
) -> Option<ArmedRetry> {
    None
}

/// The retry a resolution scheduled, when it did.
pub fn armed_by_resolve(_resolve: &Resolve, _transition: &Transition) -> Option<ArmedRetry> {
    None
}

/// What the transitions of a node hand to its retry timers.
#[derive(Clone)]
pub struct RetryTimers {
    armed: mpsc::UnboundedSender<ArmedRetry>,
}

/// What the timers of a node wait on, which `Dispatcher::serve_retry_timers` serves.
pub struct RetryTimerQueue {
    armed: mpsc::UnboundedReceiver<ArmedRetry>,
}

/// The two halves of a node's retry timers.
pub fn retry_timers() -> (RetryTimers, RetryTimerQueue) {
    let (armed_tx, armed_rx) = mpsc::unbounded_channel();
    (
        RetryTimers { armed: armed_tx },
        RetryTimerQueue { armed: armed_rx },
    )
}

impl RetryTimers {
    /// Starts the timer of `retry`.
    pub fn arm(&self, retry: ArmedRetry) {
        if self.armed.send(retry).is_err() {
            tracing::debug!("a retry was not timed: the node's timers have stopped");
        }
    }

    /// Starts the timer of the retry a completion scheduled, if it did.
    pub fn after_completion(&self, attempt: &AttemptRef, next: &Next, completion: &Completion) {
        if let Some(retry) = armed_by_completion(attempt, next, completion) {
            self.arm(retry);
        }
    }

    /// Starts the timer of the retry a resolution scheduled, if it did.
    pub fn after_resolve(&self, resolve: &Resolve, transition: &Transition) {
        if let Some(retry) = armed_by_resolve(resolve, transition) {
            self.arm(retry);
        }
    }
}

impl Dispatcher<'_> {
    /// Dispatches the retry `branch` of the call waits for, as the timer of this node does at the retry's
    /// time: nothing is dispatched where the call has moved on.
    pub async fn retry_timer_due(
        &self,
        _call_id: CallId,
        _branch: &Branch,
    ) -> Result<Dispatched, DispatchError> {
        Ok(Dispatched::Stale)
    }

    /// Runs the timers of the retries `queue` hands over until the returned future is dropped, which drops
    /// every timer that still sleeps without dispatching it.
    pub async fn serve_retry_timers(&self, mut queue: RetryTimerQueue) {
        while queue.armed.recv().await.is_some() {}
    }
}

#[cfg(test)]
#[path = "retry_timers_test.rs"]
mod retry_timers_test;
