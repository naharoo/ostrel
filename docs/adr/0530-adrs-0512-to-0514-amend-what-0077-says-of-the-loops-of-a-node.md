# 0530. ADRs 0512 to 0514 amend what 0077 says of the loops of a node

- Status: Accepted. Amends [0077](0077-core-reapers-sweepers-and-the-node-lease.md)
- Date: 2026-12-15

## Context

[0077](0077-core-reapers-sweepers-and-the-node-lease.md) says a node runs "one task running `Sweepers::run_until`"
and that a shutdown stops every loop between passes. [0511](0511-each-reaper-kind-and-each-sweeper-family-runs-on-a-task-of-its-own-because-the-jitter-draw-is-sync.md)
amends it; [0512](0512-the-tasks-of-the-kinds-belong-to-the-housekeeping-loops-so-the-drain-keeps-what-it-guaranteed-about-a-pass-in-flight.md),
[0513](0513-a-kind-that-panics-is-started-again-at-most-five-times-a-minute-and-a-kind-that-cannot-be-kept-running-makes-the-node-not-ready.md)
and [0514](0514-a-sweeper-family-has-its-own-loop-interval-jitter-draw-and-label.md) change its Decision and
Consequences too and were not linked to it.

## Decision

0512 (who owns the tasks), 0513 (restarts and the readiness of a kind that cannot be kept running) and 0514 (one
loop for each sweeper family, with `Sweepers::run_until` kept only for tests) amend 0077. Where they differ from its
text, they govern. 0511's remark that nothing else changed in `Sweepers` is read with 0514: `Sweepers` gained
`run_kind_until`.

## Consequences

- Only the Status line of 0077 and its index row change.
