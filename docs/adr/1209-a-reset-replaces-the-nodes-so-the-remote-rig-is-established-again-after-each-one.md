# 1209. A reset replaces the nodes, so the remote rig is established again after each one

- Status: Accepted
- Date: 2026-12-22

## Context

Decision 37 of [M11](https://github.com/naharoo/ostrel/blob/76bd2d6a4/docs/milestones/M11.md) resets the Backend by taking the service to zero tasks, unlinking the keys, migrating and taking it back to three. The tasks that come back are new processes at new addresses (decision 12 finds them by a Cloud Map name). The first build of the remote rig resolved the name once, did the version check, took the control token and connected one caller per node before the first reset, and so after it polled addresses that no longer answered, held clients of processes that no longer existed, and measured nodes decision 36 had never checked. The review of that build found it ([ADR 1203](1203-the-reset-command-runs-once-before-each-benchmark-and-a-node-that-is-not-ready-after-it-is-named.md) amended).

## Decision

1. *(Amended 2026-12-22: the number of nodes is an input, `--expected-nodes`, and not a count of one early resolution; the table header names no address.)* Everything the rig holds of the nodes belongs to one **establishing**, and each reset ends with a new one: the name is resolved again (or the listed urls taken as they are), the number of nodes must be the number the first resolution found, every node must answer `/readyz` 200, the version of every node is checked against the support window, the control token is taken, one caller is connected to each node and the contracts are pushed to every node. The rig of a benchmark is the rig of the establishing that followed its reset; its runs share it and nothing of it outlives it.
2. An establishing that finds the nodes not as they must be (too few addresses yet, a node not ready, a connection refused, a push refused) is tried again, up to a counted number of attempts a pace apart, each attempt bounded by a time (each ask of a node by its own timeout, the whole attempt by one more). A node outside the support window is not a state the next attempt can change: it ends the reset at once, with the exact error of the support window. Nodes that never become ready fail the reset naming how many attempts were made and the last reason.
3. *(Amended 2026-12-22: the establishing itself is tested, through the `Access` it is given; see [ADR 1216](1216-the-remote-rigs-reestablishing-is-tested-through-the-access-it-is-given-and-the-processes-of-a-test-or-a-reset-are-ended-as-a-group-by-the-kill-program.md). The double of `Fleet` below shows only that the cadence uses what a reset returns.)* The establishing is a `Fleet` the cadence is generic over, so that it is tested with a double that moves every node to new endpoints at each reset and shows lagging nodes; the reset of the test of the real tests (a command that appends a line to a file) restarts no node, and what the real run does with nodes that are replaced has not run against nodes that were. That the first establishing, before any reset, runs the same code is what prints the version of every node at the start.
4. The reset command and each ask of a node are bounded: a request has a connect and a whole-request timeout, the command a bound of its own (it is stopped and the stop is the error). The counts of attempts bound the wait; no wait counts answers only.
5. Responders and callers are placed from the first node again at the start of every run, so that every run of a benchmark has the same layout.

## Consequences

A reset costs an establishing more (a version read, a token, three connections, six pushes). A figure is never taken on nodes that were not checked after the reset that made them. The path that really replaces nodes has been run only against a double of the `Fleet` and against a reset that replaces none.

## Alternatives considered

- Re-resolving only the addresses and keeping the callers: the callers are connected to processes that no longer exist.
- Checking the version once: a reset may start a different image tag, and a figure is only as good as the version that gave it.
