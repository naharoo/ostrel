# 0785. The wake of a registration and the dispatcher of the waiting calls decide no retry, and the retries a node decides are shown where it decides them

- Status: Accepted
- Date: 2026-12-19

## Context

A retry a node decides is timed by the node's backoff draw and armed on the node's one `RetryTimers`. The tests through an embedded node with fixed draws showed it for the retry of a result a responder reported, of an admission no responder took and of an unclaimed invocation. Three continuations were left: the retry decided on a lost lease, the one decided by the dispatch a registration's wake makes, and the one decided by the dispatcher of the waiting calls (the retry of an ended wait). A mutation that dropped the draw from the dispatch of a registration's wake survived.

Reading who decides what: a lost lease is ended by the reapers' attempt-lease handler, and the end of a wait by the `Wait` reaper (`wait_due`), both of them with the reapers' dispatcher. The dispatch a registration's wake makes (`dispatch_waiting`) and the dispatcher of the waiting calls (`Waiters`, `wake_on`) only dispatch calls that are `WAITING`. Such a call is a first attempt that waits, so a dispatch of it never ends its attempt `NO_RESPONDERS` (`no_group_usable` answers `Waiting` for a call that already waits), never ends it `OVERLOADED` (that needs a call that does not wait), and ends a Broadcast whose quorum is above its groups `INCOMPLETE`, which no `retry_on` value names. The end of the wait is the reaper's, and `Waiters` says so: a waiter whose wait is over is let go. Neither dispatcher can draw a backoff or arm a timer, so the surviving mutation is equivalent to the code.

## Decision

- The retries decided on a lost lease and where the wait for a responder ends are shown through an embedded node with fixed draws: the retry is timed by the node's draw, and the node's retry timer dispatches it at its instant while the reaper of retries is an hour away. Four mutations (the reapers' lost-lease handler and `end_wait`, each given the uniform draw or the disconnected timers) each fail one of these tests.
- The wake of a registration and the dispatcher of the waiting calls keep the draw and the timers they are given, as every dispatcher of the node is built alike, and a path that gives either of them a retry decision meets a dispatcher already wired. No test shows that wiring, because no input reaches it: the existing tests that a wake leaves the end of a wait to the `Wait` entry and that a waiting call is never ended by a wake are the premise.
- A call the timer redispatches is in `BACKOFF`, and the combined step claims only a call that is `ADMITTED` (it answers `CallNotAdmitted` for any other state), so a retry takes the plain dispatch whether or not a seat serves it: the node's timer is wired with no seats and counts nothing, and the claim path serves the retry. The scenarios of `m8_retry_seats` show it through a running node (`dispatch` asked once for the retry, `dispatch_and_claim` once for the first attempt, the steering counters unmoved by the retry).

## Consequences

The row for the retry continuations is closed. A change that lets a wake end an attempt must add the test through a node that shows its draw and its timer reaching that dispatch.

## Alternatives considered

- Taking the draw and the timers off the two dispatchers: it leaves a dispatcher that cannot retry and one that must be wired by hand the day it can, for no gain.
- A test that forces a wake to decide a retry: no state of a call a wake dispatches allows it.
