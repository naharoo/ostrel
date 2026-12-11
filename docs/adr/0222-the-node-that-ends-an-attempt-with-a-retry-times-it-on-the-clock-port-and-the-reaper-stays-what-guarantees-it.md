# 0222. The node that ends an attempt with a retry times it on the Clock port, and the reaper stays what guarantees it

- Status: Accepted. Amends [0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md)
- Date: 2026-12-10

## Context

[§13.3](../spec/13-retries-redelivery.md) says the node that produced the outcome of a retried attempt sets a local timer as a fast path, and that whichever node's reaper claims the `RetryDue` entry first dispatches the retry. Until now only the reaper existed, so a retry was dispatched up to one reaper interval after its time ([`benchmarks/m2.md`](../benchmarks/m2.md)). [ADR 0176](0176-the-clock-port-also-waits-so-that-a-test-holds-every-duration-a-node-waits-on.md) lets a node wait on the `Clock` port, so a test holds the wait.

Every attempt end the core decides passes one retry rule, and the ends are in several places that each call the Backend (a result a responder reported, a lost lease, an unclaimed invocation, a pre-claim failure, an ended wait, the stop of an attempt a timer ended). The Backend already makes the dispatch of a retry atomic and idempotent: `Backend::dispatch` of an attempt applies only to a call that is `ADMITTED`, `WAITING`, or `BACKOFF` at that very attempt, answers stale otherwise, and answers stale for a retry that is not due or a call at its deadline; a dispatch that takes effect removes the `RetryDue` entry.

## Decision

- **Armed where the core reads the answer.** Each place that receives the answer of a `complete` or a `resolve` (the result a responder reported, an unclaimed invocation, a pre-claim failure, an ended wait, a lost lease) holds the node's `RetryTimers` and, when that answer says the transition led to a retry (`LedTo::Retry`, which names the attempt the retry makes and the instant it is due), hands `(call, branch, attempt, instant)` to them, the attempt and instant being the Backend's, not the request's. There is no Backend wrapper: the port is not wrapped by a pass-through of its forty methods. A replayed completion, a stale or failed transition, and an answer that led to nothing or to a redelivery arm nothing. `Next::StopAndRetryAt` arms nothing either: the call does not back off until the stopping attempt ends, which is the reaper's.
- **The timer.** `Dispatcher::serve_retry_timers`, a housekeeping loop of the node, keeps one sleeping timer per branch that backs off, wakes it when Backend time, read through the node's clock offset, reaches the instant plus a 100 ms grace (`RETRY_TIMER_GRACE`), and calls `retry_timer_due`. That reads the call and dispatches the branch exactly as the `RetryDue` reaper does, to the same Backend step; it dispatches nothing for a call that is gone, ended, cancelled, no longer backing off, or backing off for a later attempt than the one the timer was armed for, and leaves a retry that is not due, or a call at its deadline, to the Backend's stale answer.
- **No second guarantee.** The timer is a fast path. A node that stops drops its sleeping timers without dispatching them and without waiting for them (the loop stops with the node's housekeeping), and the reaper of any node still finds the `RetryDue` entry. A dispatch that fails (`NotExecuted`, ambiguous) is logged and left to the reaper: no local retry loop.
- **Once.** The timer and the reaper, or the timers of two nodes, can race the same retry. Both read the call, both dispatch; the Backend applies the first and answers stale to the second, which returns `Stale` and does nothing more. Tests hold the race open both ways at the fake Backend's read.
- **Bounded.** A branch has one timer: arming it again replaces the first. A timer ends at its dispatch, and a retry's instant is never after its call's deadline. The sleeping timers of a node are therefore at most the branches that back off after an attempt this node ended. A timer holds no lock, credit or Session: only a call identity, a branch and an instant, and it makes only the Backend calls of a dispatch.

## Consequences

- A retry is dispatched at its instant plus the grace, and the end-to-end scenario of a retry runs with a reaper interval of an hour. The scenarios that counted a `RetryDue` claim to show a retry now count the retry itself.
- Redis and the in-memory Backend need no change: the atomic step is the one the reaper already uses, pinned for the Backend by its conformance tests.
- A place that ends an attempt with a retry and is not given the node's timers arms nothing, and its retry is the reaper's: a new such place is found by the end-to-end retry scenarios, which run with a reaper interval of an hour.
- A retry scheduled by a node that dies, or by a transition whose answer was lost, is dispatched by the reaper, up to one reaper interval after its time, as before.

## Alternatives considered

- **A Backend decorator that arms from every applied retry.** Rejected: it is a pass-through of the whole port in the domain crate, which the architecture forbids, and it needs a dependency only for that. The handle in each place that reads the answer costs a parameter, and a place without one is caught by the end-to-end scenarios.
- **A timer that claims the `RetryDue` entry.** Rejected: a claim hides the entry from every other reaper for the claim ttl, which would turn a node's death into a delayed retry. The dispatch alone is atomic.
