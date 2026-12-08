# 0176. The Clock port also waits, so that a test holds every duration a node waits on

- Status: Accepted
- Date: 2026-12-08

## Context

The `Clock` port was `fn now(&self) -> Ts`. A node waits on durations that decide what it does (the backoff of an
admission retry, the `retry_after` of a throttle) with the runtime's timer, so a scenario that moves the injected
clock cannot make such a wait end, and a scenario that wants it to end waits real time. End-to-end scenarios that were reduced to what every
schedule gives (a throttle waited out at admission, a retry that avoids the Session that failed, a token's
lifetime) have the same root: the time a node reads and the time it waits on are not the same clock.

## Decision

The `Clock` port gains `fn sleep_until(&self, until: Ts) -> Sleep<'_>`, where `Sleep<'a>` is
`Pin<Box<dyn Future<Output = ()> + Send + 'a>>`. A sleeper completes once the clock reads `until` or later, and at
once when it already does.

- `SystemClock` never runs slower than the monotonic clock: a reading is the later of the wall clock and the
  previous reading plus the monotonic time since it (the process-wide previous reading is kept under a lock). A
  wall clock stepped back cannot lengthen the budget of an admission or a wait, which were accounted on a
  monotonic clock before this port existed, so no guarantee weakens; one stepped forward is followed. It sleeps
  once on the runtime's timer for the span from its reading to `until`, so the sleep ends once a reading is at
  `until` or later. It does not re-read the clock after the timer fires: a runtime whose timer is paused finishes
  the sleep while the clock stands still, and a loop on the clock would spin forever there.
- `ManualClock` registers the waker of a polled sleeper under `(until, creation number)`. `advance` and `set` move
  the time first and then wake the sleepers whose instant was reached, in the order of their instants (creation
  order within one instant), with the lock released. A sleeper created after the move past its instant completes
  at once. A dropped sleeper leaves the registry. Real time never completes a manual sleeper.
- The method is object safe and the future is `Send`, so a node holds `Arc<dyn Clock>` and spawns tasks that wait
  on it.
- Nothing narrower works: a method that only returns "the time until" would make the caller sleep on the runtime's
  timer again, and a callback registered with the clock would give every caller its own cancellation.

## Consequences

Every implementor of `Clock` (the e2e file clock, the doubles of the tests) states how it waits. A rule's duration
a node waits on is moved onto the port by the changes that follow; what stays on the runtime's timer is a failure
bound or a metric, listed with its reason. `ostrel-backend` depends on `tokio` unconditionally (for the system
clock's timer); the dependency was already optional behind `conformance`.
