# 0512. The tasks of the kinds belong to the housekeeping loops, so the drain keeps what it guaranteed about a pass in flight

- Status: Accepted. Amended by [0526](0526-a-pass-the-drain-gave-up-on-is-aborted-and-awaited-before-the-nodes-lease-is-given-up.md)
- Date: 2026-12-15

## Context

The drain polls the housekeeping loops after it flips the housekeeping switch, until they end or the drain timeout
runs out, and then drops them where they stand. A reaper stops only while it waits, so a pass in flight finishes
before the loop ends, and a pass that outlasts the drain timeout is abandoned with the loops.

## Decision

The tasks of the kinds live in a `JoinSet` owned by one future (`run_kinds`) that `housekeeping_loops` polls with
the other loops. Flipping the switch tells every kind to stop at its next wait; each task finishes the pass it is
in; the future ends when the last task has. The drain polls it exactly as it polled the interleaved loops, so the
guarantee is unchanged: a pass in flight is waited for until the drain timeout, and what outlasts it is abandoned
by dropping the future, which aborts every task. Nothing is detached.

## Consequences

- The existing drain and housekeeping suites pass with no assertion changed; two tests show a pass in flight is
  waited for until it ends and that an abandoned pass leaves no task alive.
- A claim a reaper held when it was abandoned is released by the claim ttl, as before.
