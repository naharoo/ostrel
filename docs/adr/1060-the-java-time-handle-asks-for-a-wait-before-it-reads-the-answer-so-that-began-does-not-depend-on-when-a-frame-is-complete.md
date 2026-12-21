# 1060. The Java time handle asks for a wait before it reads the answer, so that `began` does not depend on when a frame is complete

- Status: Accepted
- Date: 2026-12-21

## Context

[1049](1049-began-counts-a-timer-when-the-sdk-arms-it-whether-or-not-it-is-ever-polled-so-that-the-count-does-not-depend-on-when-a-runtime-looks-at-it.md) rules that `began` counts a timer at the ask. [1051](1051-the-python-time-handle-asks-for-a-wait-before-it-reads-the-answer-because-began-counts-a-timer-at-the-ask.md) removed Python's conditional ask and left Java's, because Java passed all 125 scenarios and there was no red to justify changing a green port.

Java's `Time.within` asked its source for the wait only `if (!future.isDone())`, read synchronously at the instant of the call. It satisfied the `began: 2` assertion because a frame from the network has had no chance to arrive by then, so the pass depended on **when** it looked, not on what it asked.

## Decision

The red came first, as a unit test of `within` that hands it a future **already completed** (one with a value, one failed) and asserts the wait was started once and is no longer asleep. Both failed on the old code with `expected: <1> but was: <0>`, and the red is the body of the commit that precedes the change.

`within` now asks its source for the wait unconditionally, then waits for the future or the timer, then reads the answer. The re-checks of `isDone()` after the wait are kept: they are what lets an answer present when the race ends win over a wait that ended beside it, and they are not a look before the ask. A timer asked for and not needed is cancelled. The observable contract is otherwise unchanged: the value, the cause of a failure, `Elapsed` and the interrupt flag are as before.

The existing test of an answer already present had asserted only that no timer was asleep afterwards; it now also asserts that one was started, so no test is left describing the old behaviour.

## Consequences

- `began` names the same timers on all four ports whether or not a frame was complete when the read began.
- One timer object is created and cancelled per already-answerable read; the answer still wins. The
  cancellation has to remove the task as well as mark it: a `ScheduledThreadPoolExecutor` keeps a
  cancelled task queued until its delay elapses unless `setRemoveOnCancelPolicy(true)` is set, and
  the reads this decision arms a timer for are the frequent ones — `CallStream.pull` asks once per
  frame, with a bound of three keepalive intervals — so without the policy a stream under load
  holds one dead task per buffered frame for the whole of that bound. The factory that builds the
  timer executor sets it.
- The row of `docs/DEFERRED.md` for the Java time handle is deleted.
- No conformance scenario was added: the unit red guards the rule where it lives, over the manual clock's own `started` count, and the existing scenarios stay green.
