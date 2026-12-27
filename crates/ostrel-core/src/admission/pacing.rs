//! How many admissions of a node are with the Backend at once, and how many wait for their turn.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use ostrel_backend::{Clock, instant_after};
use ostrel_values::Ts;

use crate::metrics::{AdmissionRefusal, Metrics};

/// Why an admission was refused before it asked the Backend anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacingRefusal {
    /// The queue held its bound when the admission arrived.
    QueueFull,
    /// The deadline of the call had passed when its turn came, or while it waited.
    DeadlinePassed,
}

impl PacingRefusal {
    pub fn reason(self) -> AdmissionRefusal {
        match self {
            Self::QueueFull => AdmissionRefusal::QueueFull,
            Self::DeadlinePassed => AdmissionRefusal::DeadlinePassed,
        }
    }
}

/// A limit of the pacing that cannot be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PacingLimitsInvalid {
    #[error("the admission queue bound must be at least 1")]
    ZeroQueueBound,
    #[error("the admission cap must be at least 1")]
    ZeroInFlightCap,
}

/// The pacing of one node's admissions, shared by every admission of the node.
#[derive(Clone)]
pub struct AdmissionPacing {
    shared: Arc<Shared>,
}

struct Shared {
    queue_bound: usize,
    max_in_flight: usize,
    state: Mutex<State>,
    metrics: Option<Arc<Metrics>>,
}

#[derive(Default)]
struct State {
    in_flight: usize,
    /// How many of `waiters` are not yet handed a place, kept beside them so that reading it never walks them.
    queued: usize,
    /// In the order of arrival, which the ids follow.
    waiters: BTreeMap<u64, Waiter>,
    next_id: u64,
}

struct Waiter {
    granted: bool,
    waker: Option<Waker>,
}

impl State {
    fn enqueue(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.waiters.insert(
            id,
            Waiter {
                granted: false,
                waker: None,
            },
        );
        self.queued += 1;
        id
    }

    fn remove(&mut self, id: u64) -> Option<Waiter> {
        let gone = self.waiters.remove(&id)?;
        if !gone.granted {
            self.queued -= 1;
        }
        Some(gone)
    }

    /// Hands a place that is free under `cap` to the admission that has waited longest. The scan passes over the
    /// waiters already handed a place and not yet run, which are the oldest and never more than `cap`.
    fn hand_over(&mut self, cap: usize) {
        if self.in_flight >= cap || self.queued == 0 {
            return;
        }
        if let Some(next) = self.waiters.values_mut().find(|waiter| !waiter.granted) {
            next.granted = true;
            self.queued -= 1;
            self.in_flight += 1;
            if let Some(waker) = next.waker.take() {
                waker.wake();
            }
        }
    }
}

/// A place under the admission cap, held from the first try of an admission to the end of its last, and given
/// up when it is dropped.
pub struct AdmissionSlot {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for AdmissionSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdmissionSlot").finish_non_exhaustive()
    }
}

impl Drop for AdmissionSlot {
    fn drop(&mut self) {
        self.shared.release();
    }
}

impl Shared {
    fn locked(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn release(&self) {
        let mut state = self.locked();
        state.in_flight = state.in_flight.saturating_sub(1);
        state.hand_over(self.max_in_flight);
        self.show_depth(&state);
    }

    fn show_depth(&self, state: &State) {
        if let Some(metrics) = &self.metrics {
            metrics.admission_queue_depth(state.queued);
        }
    }

    fn waited(&self, waited: Duration) {
        if let Some(metrics) = &self.metrics {
            metrics.admission_queue_waited(waited);
        }
    }
}

/// An admission in the queue: gives its turn up when dropped before it ended.
struct Queued {
    shared: Arc<Shared>,
    id: u64,
    ended: bool,
}

impl Drop for Queued {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let mut state = self.shared.locked();
        if state.remove(self.id).is_some_and(|gone| gone.granted) {
            state.in_flight = state.in_flight.saturating_sub(1);
            state.hand_over(self.shared.max_in_flight);
        }
        self.shared.show_depth(&state);
    }
}

impl AdmissionPacing {
    pub fn new(queue_bound: u32, max_in_flight: u32) -> Result<Self, PacingLimitsInvalid> {
        if queue_bound == 0 {
            return Err(PacingLimitsInvalid::ZeroQueueBound);
        }
        if max_in_flight == 0 {
            return Err(PacingLimitsInvalid::ZeroInFlightCap);
        }
        Ok(Self::limited(queue_bound, max_in_flight, None))
    }

    fn limited(queue_bound: u32, max_in_flight: u32, metrics: Option<Arc<Metrics>>) -> Self {
        Self {
            shared: Arc::new(Shared {
                queue_bound: usize::try_from(queue_bound).unwrap_or(usize::MAX),
                max_in_flight: usize::try_from(max_in_flight).unwrap_or(usize::MAX),
                state: Mutex::new(State::default()),
                metrics,
            }),
        }
    }

    /// The depth and the waits of the queue are recorded in `metrics`.
    #[must_use]
    pub fn measured_by(self, metrics: Arc<Metrics>) -> Self {
        let queue_bound = u32::try_from(self.shared.queue_bound).unwrap_or(u32::MAX);
        let max_in_flight = u32::try_from(self.shared.max_in_flight).unwrap_or(u32::MAX);
        Self::limited(queue_bound, max_in_flight, Some(metrics))
    }

    /// How many admissions wait for a place.
    pub fn queued(&self) -> usize {
        self.shared.locked().queued
    }

    /// How many admissions hold a place.
    pub fn in_flight(&self) -> usize {
        self.shared.locked().in_flight
    }

    /// A place that is taken at once, ahead of the queue and over the cap where it is full: for the admission that
    /// probes a Backend that stopped confirming, which exists to reach it.
    pub fn take_place_ahead(&self) -> AdmissionSlot {
        self.shared.locked().in_flight += 1;
        AdmissionSlot {
            shared: Arc::clone(&self.shared),
        }
    }

    /// A place under the cap for an admission whose call has `left` of its time, read on `clock`.
    pub async fn enter(
        &self,
        clock: &dyn Clock,
        left: Duration,
    ) -> Result<AdmissionSlot, PacingRefusal> {
        if left.is_zero() {
            return Err(PacingRefusal::DeadlinePassed);
        }
        let arrived = clock.now();
        let deadline = instant_after(arrived, left);
        let mut queued = match self.take_place_or_queue()? {
            Entry::Placed(slot) => return Ok(slot),
            Entry::Queued(queued) => queued,
        };
        let mut deadline_sleep = deadline.map(|at| clock.sleep_until(at));
        let answered = std::future::poll_fn(|cx| {
            if let Some(sleep) = deadline_sleep.as_mut() {
                let _registered = Pin::new(sleep).poll(cx);
            }
            self.poll_queued(&mut queued, clock, arrived, deadline, cx)
        })
        .await;
        queued.ended = true;
        answered
    }

    fn take_place_or_queue(&self) -> Result<Entry, PacingRefusal> {
        let mut state = self.shared.locked();
        if state.in_flight < self.shared.max_in_flight {
            state.in_flight += 1;
            return Ok(Entry::Placed(AdmissionSlot {
                shared: Arc::clone(&self.shared),
            }));
        }
        if state.queued >= self.shared.queue_bound {
            return Err(PacingRefusal::QueueFull);
        }
        let id = state.enqueue();
        self.shared.show_depth(&state);
        Ok(Entry::Queued(Queued {
            shared: Arc::clone(&self.shared),
            id,
            ended: false,
        }))
    }

    fn poll_queued(
        &self,
        queued: &mut Queued,
        clock: &dyn Clock,
        arrived: Ts,
        deadline: Option<Ts>,
        cx: &mut Context<'_>,
    ) -> Poll<Result<AdmissionSlot, PacingRefusal>> {
        let now = clock.now();
        let late = deadline.is_some_and(|at| now >= at);
        let mut state = self.shared.locked();
        let Some(waiter) = state.waiters.get_mut(&queued.id) else {
            return Poll::Ready(Err(PacingRefusal::DeadlinePassed));
        };
        if !waiter.granted && !late {
            waiter.waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let granted = waiter.granted;
        state.remove(queued.id);
        self.shared.show_depth(&state);
        drop(state);
        self.shared.waited(elapsed(arrived, now));
        queued.ended = true;
        let place = granted.then(|| AdmissionSlot {
            shared: Arc::clone(&self.shared),
        });
        match place {
            Some(slot) if !late => Poll::Ready(Ok(slot)),
            Some(_late_place) => Poll::Ready(Err(PacingRefusal::DeadlinePassed)),
            None => Poll::Ready(Err(PacingRefusal::DeadlinePassed)),
        }
    }
}

enum Entry {
    Placed(AdmissionSlot),
    Queued(Queued),
}

fn elapsed(from: Ts, to: Ts) -> Duration {
    Duration::from_micros(
        u64::try_from(to.unix_micros().saturating_sub(from.unix_micros())).unwrap_or(0),
    )
}

#[cfg(test)]
#[path = "pacing_test.rs"]
mod pacing_test;
