//! The retry timer of a node: the node that ends an attempt with a retry waits for the retry's time and
//! dispatches it, so that the retry does not wait for a reaper's next pass.

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::future::{AbortHandle, Abortable};
use futures_util::stream::FuturesUnordered;
use ostrel_backend::types::{Completion, LedTo, Made, Moved, Resolve, ResolveTarget, Transition};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_values::Ts;
use tokio::sync::mpsc;

use super::{DispatchError, Dispatched, Dispatcher};
use crate::armed_waits::{Instance, RETRY_TIMER_KIND, instance};
use crate::call_log::{CallLogContext, LogTrace};
use crate::node_clock::instant_after;

/// How long after its instant a retry timer wakes: the Backend's own reaper owns the retry until then.
pub const RETRY_TIMER_GRACE: Duration = Duration::from_millis(100);

/// A retry a transition of this node scheduled: the branch of the call that backs off, and when it is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmedRetry {
    pub call_id: CallId,
    pub branch: Branch,
    pub attempt: AttemptNumber,
    pub at: Ts,
    /// The trace the call is in, which the lines of the timer carry; none where the call is in no trace a node
    /// can read.
    pub trace: Option<LogTrace>,
}

/// The retry the Backend made of a result's completion, when it made one: the answer is the Backend's own, so
/// a replay, a refusal and an answer that led to anything but a retry arm nothing.
pub fn armed_by_completion(attempt: &AttemptRef, completion: &Completion) -> Option<ArmedRetry> {
    let Completion::Accepted { moved, .. } = completion else {
        return None;
    };
    armed_by_move(attempt.call_id, attempt.branch.clone(), moved)
}

/// The retry the Backend made of a resolution, when it made one.
pub fn armed_by_resolve(resolve: &Resolve, transition: &Transition) -> Option<ArmedRetry> {
    let Transition::Applied(moved) = transition else {
        return None;
    };
    let (call_id, branch) = match &resolve.target {
        ResolveTarget::Attempt(attempt) => (attempt.call_id, attempt.branch.clone()),
        ResolveTarget::Branch {
            call_id, branch, ..
        } => (*call_id, branch.clone()),
        ResolveTarget::Call(call_id) | ResolveTarget::Unclaimed { call_id, .. } => {
            (*call_id, Branch::Unicast)
        }
    };
    armed_by_move(call_id, branch, moved)
}

fn armed_by_move(call_id: CallId, branch: Branch, moved: &Moved) -> Option<ArmedRetry> {
    let LedTo::Retry { attempt, at, .. } = &moved.call.led_to else {
        return None;
    };
    (moved.made == Made::New).then_some(ArmedRetry {
        call_id,
        branch,
        attempt: *attempt,
        at: *at,
        trace: None,
    })
}

impl ArmedRetry {
    /// What the lines of the retry's timer carry: the call, and the trace it is in where it is in one.
    fn log_context(&self) -> CallLogContext {
        let context = CallLogContext::of(self.call_id);
        match &self.trace {
            Some(trace) => context.in_call_trace(trace),
            None => context,
        }
    }
}

/// The name of the instance a retry's timer announces, made only where instances are announced.
struct TimerLabel<'a>(&'a ArmedRetry);

impl std::fmt::Display for TimerLabel<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{RETRY_TIMER_KIND}:{}/{}",
            self.0.call_id, self.0.branch
        )
    }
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

impl RetryTimerQueue {
    /// The retries armed since the last call, in the order they were armed.
    #[cfg(test)]
    pub(crate) fn armed_so_far(&mut self) -> Vec<ArmedRetry> {
        std::iter::from_fn(|| self.armed.try_recv().ok()).collect()
    }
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
    /// Timers nobody serves: what a retry arms is dropped. A node that runs no retry timers is built with it.
    pub fn disconnected() -> Self {
        retry_timers().0
    }

    /// Starts the timer of `retry`.
    pub fn arm(&self, retry: ArmedRetry) {
        if self.armed.send(retry).is_err() {
            tracing::debug!("a retry was not timed: the node's timers have stopped");
        }
    }

    /// Starts the timer of the retry a completion scheduled, if it did.
    pub fn after_completion(
        &self,
        attempt: &AttemptRef,
        completion: &Completion,
        trace: Option<LogTrace>,
    ) {
        if let Some(retry) = armed_by_completion(attempt, completion) {
            self.arm(ArmedRetry { trace, ..retry });
        }
    }

    /// Starts the timer of the retry a resolution scheduled, if it did.
    pub fn after_resolve(
        &self,
        resolve: &Resolve,
        transition: &Transition,
        trace: Option<LogTrace>,
    ) {
        if let Some(retry) = armed_by_resolve(resolve, transition) {
            self.arm(ArmedRetry { trace, ..retry });
        }
    }
}

impl Dispatcher<'_> {
    /// Dispatches the retry `retry` names, as the timer of this node does at the retry's time. It dispatches
    /// nothing where the call has moved on: ended, cancelled, dispatched by another timer or a reaper, or
    /// backing off for a later attempt than the one the timer was armed for, whose retry is not this one's.
    /// A retry that is not due, or a call at its deadline, is left to the Backend's dispatch, which answers
    /// stale; the `RetryDue` entry is the reaper's, and a dispatch that took effect removes it.
    pub async fn retry_timer_due(&self, retry: &ArmedRetry) -> Result<Dispatched, DispatchError> {
        match self.backing_off_call(retry.call_id, &retry.branch).await? {
            Some(call) if call.attempt() == retry.attempt => self.redispatch(&call).await,
            Some(_) | None => Ok(Dispatched::Stale),
        }
    }

    /// Runs the timers of the retries `queue` hands over until the returned future is dropped, which drops
    /// every timer that still sleeps without dispatching it.
    ///
    /// A timer holds nothing but its call's identity and instant: no lock, no credit and no Session. A branch
    /// has one timer, so arming it again replaces the first, and a timer ends at its dispatch, which a retry
    /// does not outlive its call's deadline. The timers of a node are therefore bounded by the branches that
    /// back off after an attempt this node ended, and a retry the loop never saw is the reaper's.
    pub async fn serve_retry_timers(&self, mut queue: RetryTimerQueue) {
        let mut sleeping = FuturesUnordered::new();
        let mut handles: BTreeMap<(CallId, Branch), (u64, AbortHandle)> = BTreeMap::new();
        let mut generation = 0_u64;
        let mut arming = true;
        while arming || !sleeping.is_empty() {
            tokio::select! {
                armed = queue.armed.recv(), if arming => {
                    let Some(retry) = armed else {
                        arming = false;
                        continue;
                    };
                    generation += 1;
                    let key = (retry.call_id, retry.branch.clone());
                    let (handle, registration) = AbortHandle::new_pair();
                    if let Some((_, replaced)) = handles.insert(key.clone(), (generation, handle)) {
                        replaced.abort();
                    }
                    let timer = Abortable::new(self.fire(retry), registration);
                    sleeping.push(async move { (key, generation, timer.await) });
                }
                Some((key, timed, _)) = sleeping.next(), if !sleeping.is_empty() => {
                    if handles.get(&key).is_some_and(|(held, _)| *held == timed) {
                        handles.remove(&key);
                    }
                }
            }
        }
    }

    /// Waits for the retry's instant, then dispatches it. A failure is the reaper's to finish. The timer is
    /// announced as an instance for as long as it lives, named by its call and its branch.
    async fn fire(&self, retry: ArmedRetry) {
        let announcing = instance(&TimerLabel(&retry));
        let wakes_at = Ts::try_from(
            retry
                .at
                .unix_micros()
                .saturating_add(i64::try_from(RETRY_TIMER_GRACE.as_micros()).unwrap_or(i64::MAX)),
        );
        let Ok(wakes_at) = wakes_at else {
            return;
        };
        if !self.sleep_until_backend_time(wakes_at, &announcing).await {
            return;
        }
        let line = retry.log_context().span();
        match self.retry_timer_due(&retry).await {
            Ok(dispatched) => line.in_scope(|| tracing::debug!(?dispatched, "a retry timer fired")),
            Err(error) => line.in_scope(|| {
                tracing::warn!(
                    %error,
                    "a retry timer could not dispatch its retry; the reaper does"
                );
            }),
        }
    }

    /// Sleeps on the node's clock until Backend time reaches `at`, reading the offset again after each sleep
    /// since it can move; false when Backend time cannot be read or the sleep cannot be expressed.
    async fn sleep_until_backend_time(&self, at: Ts, announcing: &Instance) -> bool {
        loop {
            let Ok(now) = self.clock.backend_now() else {
                return false;
            };
            let remaining = at.unix_micros().saturating_sub(now.unix_micros());
            let Ok(remaining) = u64::try_from(remaining) else {
                return true;
            };
            if remaining == 0 {
                return true;
            }
            let Some(wake_at) =
                instant_after(self.clock.local_now(), Duration::from_micros(remaining))
            else {
                return false;
            };
            announcing
                .announced(self.clock.local().sleep_until(wake_at))
                .await;
        }
    }
}

#[cfg(test)]
#[path = "retry_timers_test.rs"]
mod retry_timers_test;
