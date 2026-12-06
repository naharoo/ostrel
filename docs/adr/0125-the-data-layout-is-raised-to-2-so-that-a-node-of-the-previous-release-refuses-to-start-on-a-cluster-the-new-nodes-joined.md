# 0125. The data layout is raised to 2, so that a node of the previous release refuses to start on a cluster the new nodes joined

- Status: Accepted
- Date: 2026-12-06

## Context

[Appendix D](../spec/d-redis-key-schema.md) requires that a node of layout N−1 keeps working during a rollout or refuses to start with a clear message. This release stores nothing in a shape the previous release cannot read: a new node reads layout-1 records as they meant. But the previous release mishandles the calls new nodes admit and the state they keep: its reapers end an at-least-once attempt whose Responder died `RESPONDER_LOST` and a queue expiry with no retry ([ADR 0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md), [ADR 0111](0111-the-node-that-admits-a-call-dispatches-it-and-the-watchdog-is-for-the-node-that-died.md)), its `Dispatch` watchdog cannot dispatch a Broadcast or a waiting call, it drops the progress reports the `Progress` reaper of the new nodes depends on, and it knows neither `exp:held:<kind>` nor a call's `retry_due` field nor an attempt-naming `ResolveTarget::Branch`. Staying at layout 1 would let such a node start beside the new ones.

The layout mechanism is [`check_layout`](../../crates/ostrel-backend/src/layout.rs) on a node's start and `ostrel migrate`, which alone writes the version: a node that finds none or an older layout refuses and says to run `ostrel migrate`; one that finds a newer layout refuses and says to upgrade the node.

## Decision

`LAYOUT_VERSION` is 2. `migrate(to)` accepts only `to = 2` (anything else is `Invalid`); a Backend with no layout gets 2, a Backend at 1 is raised to 2 by writing the version, since nothing stored changes shape, a Backend at 2 is unchanged, and a Backend at a newer layout is refused with `Conflict`. The Redis `migrate` script raises the version only from the previous layout, atomically.

A node of this release refuses to start on a Backend at layout 1 until `ostrel migrate` has run, and a node of the previous release refuses to start on a Backend at layout 2 ("upgrade the node"). Rolling upgrade across this boundary is not supported: the operator stops the nodes of the previous release, runs `ostrel migrate`, then starts the new nodes. A node of the previous release that is still running when `ostrel migrate` raises the layout is not stopped by it, so the order matters: the Job runs after the old nodes are gone.

## Consequences

An upgrade from the previous release has downtime for the length of a restart; calls in flight stay in the Backend and finish after it. No stored record needs rewriting. A later release that changes a stored shape adds its migration to the same mechanism.

## Alternatives considered

- **Keep layout 1 and rely on rollout order.** Nothing stops a previous node from starting; rejected, because the damage is silent.
- **A node that rechecks the layout while it runs and stops when it rises.** Only helps nodes that already have the recheck; the previous release has none.
