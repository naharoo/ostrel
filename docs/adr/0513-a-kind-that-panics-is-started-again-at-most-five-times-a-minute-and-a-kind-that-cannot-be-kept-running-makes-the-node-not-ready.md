# 0513. A kind that panics is started again, at most five times a minute, and a kind that cannot be kept running makes the node not ready

- Status: Accepted. Amended by [0527](0527-the-restart-window-of-a-kind-is-read-from-the-nodes-clock.md)
- Date: 2026-12-15

## Context

A reaper kind that died silently is a call that never times out, a dispatch nobody makes or an attempt nobody
ends; a sweeper family that died is a record family that grows without bound. A task that panics ends alone, and
nothing else notices.

## Decision

`run_kinds` logs a panic at `error` with the kind's name and starts the kind again at once, at most five times
within one minute of the node's monotonic time. A restart older than the window counts no more, so a kind that
fails once a month is restarted for ever. A kind that panics a sixth time within the window, or ends before the
switch was flipped, is logged, not started again, and withdraws the `TasksRunning` readiness check, so the node
stops taking traffic and the operator sees a node that cannot do its housekeeping; the other kinds are not
touched. A panic after the switch was flipped is logged and the kind is not started again, because the node is
stopping. No metric is added: the lines are the count, and the metric set is a spec table.

## Consequences

- A kind that panics because of one poisoned entry comes back; one that panics at every start surfaces as a node
  that is not ready rather than a node that quietly stops expiring calls.
- The restart does not release the claim the dead task held: the claim ttl returns its entries, as it does when a
  node dies.
