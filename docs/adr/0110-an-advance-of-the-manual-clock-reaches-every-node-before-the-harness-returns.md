# 0110. An advance of the manual clock reaches every node before the harness returns

- Status: Accepted. Amends [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md). Amended by [0131](0131-a-node-moves-its-own-clock-before-the-time-its-scripts-hand-the-backend.md), [0177](0177-a-cluster-on-a-manual-clock-can-stand-still-between-its-advances.md)
- Date: 2026-12-05

## Context

[ADR 0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md) moves the time of every node and of the Backend through one offset file, and says that a timestamp a node computes itself, such as the deadline of a call it admits, follows an advance when the node next refreshes the offset between its clock and Backend time, at most ten seconds later ([§11.1](../spec/11-call-lifecycle.md)). A call admitted right after an advance of more than its timeout therefore got a deadline in the old time and ended `DEADLINE_EXCEEDED` before a responder saw it. Every scenario that crosses a window and then calls had to wait for the refresh.

Two ways out were open: make the node's own clock the manual one, or force the refresh. The first moves the clock that the access tokens are checked against, which the SDK renews by real time, so a call after an advance of more than the token's lifetime would be refused `UNAUTHENTICATED` for a reason that has nothing to do with the scenario.

## Decision

**The refresh is forced, by a condition the harness waits on.** `ostrel-core` gains a `test-clock` feature, off by default, that adds `node_clock::forced_refresh`: `request()` makes every node clock of the process read Backend time at once and answers the number of the request, and `refreshed()` is the number of the last request a successful read covered. Without the feature `NodeClock::follow` is what it was; with it, `follow` also wakes on a request. Nothing in `ostrel` calls the module, so `ostrel serve` never honours a manual clock, and a build that enables the feature links code into the node that no path of it reaches, as the `test-clock` feature of the Redis adapter already does for the whole of the end-to-end build.

**The suite's node binary asks, the harness waits.** When its environment names the clock file, `ostrel-e2e-node` installs the process clock as before and starts a thread that looks at the file every few milliseconds. When the offset differs from the one it last saw, it requests a refresh, waits until `refreshed()` reaches the request, and writes the offset it covered to `clock-ack-<pid>` beside the clock file, whole. `Cluster::advance_clock` writes the new offset, then waits, bounded, until every running node's acknowledgement has reached it. A node that has exited is not waited for, and a node that starts later reads the moved clock as it starts, so no advance waits on a node that cannot answer. `advance_clock` is `async` for that reason.

**What a scenario author can rely on.** When `advance_clock` returns, every running node computes its own timestamps (the deadline and the instants of a call it admits next, the queue expiry of a dispatch) in the new time, and the Backend's expiries already follow it. An advance larger than a responder's `lease_ttl` still ends the lease, so a scenario that keeps a responder through an advance gives it a `lease_ttl` longer than the advance.

## Consequences

The row of [M2.md](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md) is closed. A scenario that admits a call right after an advance needs no wait. The wait of `advance_clock` is a few milliseconds per node and is bounded by the suite's grace, not by the refresh interval.

`ostrel-e2e` depends on `ostrel-core` for the hook, which `dependency-rules.toml` allows. The harness's own thread polls a file: it is in the node process under test, and nothing a scenario orders depends on its interval, only on its acknowledgement.

## Alternatives considered

- **The node's clock is the manual one.** Rejected, as above: it ages the tokens and every other check made against the local clock.
- **A shorter refresh interval in the config.** Rejected: a new key of the product for a test, and still a wait on time, not on a condition.
- **The harness sends a signal and the node handles it.** Rejected: the node's runtime belongs to `ostrel`, which would have to install a handler that exists only for the suite.
