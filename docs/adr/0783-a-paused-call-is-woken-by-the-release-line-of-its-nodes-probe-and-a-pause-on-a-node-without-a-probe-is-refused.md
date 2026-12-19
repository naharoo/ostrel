# 0783. A paused call is woken by the release line of its node's probe, and a pause on a node without a probe is refused

- Status: Accepted. Amends [0227](0227-the-wake-of-waiting-calls-is-a-named-loop-and-the-steps-without-a-loop-are-counted.md)
- Date: 2026-12-18

## Context

[ADR 0227](0227-the-wake-of-waiting-calls-is-a-named-loop-and-the-steps-without-a-loop-are-counted.md) left one poll in a node: a call paused at the Backend decorator (`Interventions::pause_next`) looked at its arm file every 5 ms to notice that the pause had been released, and named a `release` message on the probe as the replacement. The replacement was built: a paused call now waits on a notice of its node, and the probe of the node (the one a node on a manual clock serves, [ADR 0226](0226-a-scenario-learns-the-loops-of-a-node-by-asking-it-and-the-answer-is-taken-after-the-ask.md)) gives it on the line `release`. A node without a probe, which is a node on the system clock, has no way to wake a call it paused.

## Decision

- A release of pauses (`Interventions::release_pauses`, `release_pause`) rewrites the arm file and then tells the probe of the launch the line `release`; the node answers `done` once the paused calls were notified, and anything else is a failure of the release.
- `Interventions::disarm` tells the probe too when the arm file held a pause, so that a disarmed node does not keep a call paused.
- `pause_next` on a launch without a probe is refused (`Unsupported`), and a release that removes a pause from a launch without one fails: a pause that nothing can end is never armed, and a release never reports success for a call that stays paused.

## Consequences

The 5 ms poll is gone from the node, and a pause no longer exists on a node on the system clock. Every scenario that pauses a call runs on a manual clock, as the write-race and waiter scenarios already do.

## Alternatives considered

- Keep the poll for nodes without a probe: it would leave a second wake mechanism and a cadence in the decorator for a case no scenario has.
