# 0132. Under an injected clock a script runs at the latest time any script of its prefix was given

- Status: Accepted. Amends [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md)
- Date: 2026-12-07

## Context

On Redis `TIME` every script of every node runs at one time that never goes back from one script to the next. Under the `test-clock` feature of the Redis adapter ([ADR 0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md)) each connection hands its scripts its own clock reading as their last argument. Two nodes of an end-to-end cluster read their clocks and then reach Redis in an order of their own, so a script could run at a time earlier than the script before it.

A rate quota showed it. `quotas::a_burst_across_two_nodes_admits_exactly_the_budget_…` sends eight calls at once through two nodes; one of them, applied after a call that had read a later time, was throttled with a `retry_after` of 72 µs where the whole token interval was due (1 of 40 runs at ten threads). The scenario had carried a tolerance for the opposite sign of the same disorder, a wait longer than the whole.

## Decision

**The injected prelude keeps the latest time given.** `backend_now()` of a script under an injected clock reads `<prefix>time:injected`; when the reading the script was given is later it stores it and runs at it, otherwise the script runs at the stored time. The time is read once for a script. The key is under the key prefix, so the clocks of two prefixes on one Redis stay apart, as the conformance suite needs.

Scripts on Redis `TIME` are byte for byte what they were: the key and the rule exist only in the prelude the feature compiles in, which `ostrel serve` never does.

## Consequences

Injected time has the property of Redis `TIME` the rules lean on. The scenario's tolerance for a wait past the whole is removed, and `Wait::of` loses its `skew`.

A Backend under an injected clock stores one key no production Backend has. It is not part of the data layout, and the adapter's tests that list every key leave it out by name. A clock that is moved back does not take the time of its prefix back; `ManualClock` and the harness's clock only go forward.

A node whose clock is behind another's now has its scripts run a little ahead of its own reading, by the real time between the two readings. The instants a node computes itself are on its own reading, as on Redis `TIME`, where a node's Backend time is an estimate too.

## Alternatives considered

- **The tolerance stays and is widened to both signs.** Rejected: a throttled call told to wait microseconds is a wrong answer the scenario exists to catch.
- **One clock for the whole cluster, read by the Backend itself.** That is Redis `TIME`; the manual clock exists because it cannot be moved.
