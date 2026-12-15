# 0527. The restart window of a kind is read from the node's clock

- Status: Accepted. Amends [0513](0513-a-kind-that-panics-is-started-again-at-most-five-times-a-minute-and-a-kind-that-cannot-be-kept-running-makes-the-node-not-ready.md)
- Date: 2026-12-15

## Context

[0513](0513-a-kind-that-panics-is-started-again-at-most-five-times-a-minute-and-a-kind-that-cannot-be-kept-running-makes-the-node-not-ready.md)
counts restarts "within one minute of the node's monotonic time". The code counted them on the runtime's clock,
a second clock beside the `Clock` port the rest of the node's waits and windows use.

## Decision

`run_kinds` takes the node's local clock and counts a restart at `monotonic_now()` of it. A minute of the
runtime's time that the node's clock did not see clears no restart, and a minute of the node's clock clears them
whatever the runtime's time did.

## Consequences

- The window is deterministic on a manual clock: five restarts within a minute and a sixth panic give the kind up;
  five, a minute of the node's clock, and a sixth is restarted. Both are tests, and a third shows that runtime time
  alone does not clear the window.
- The old test of the window slept on the runtime's clock and is replaced by the second of these.
