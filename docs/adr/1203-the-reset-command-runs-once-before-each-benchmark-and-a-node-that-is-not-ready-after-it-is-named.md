# 1203. The reset command runs once before each benchmark, and a node that is not ready after it is named

- Status: Accepted
- Date: 2026-12-22

## Context

Decisions 37 and 38 give the remote rig a reset command that the bench environment provides (stop the nodes, unlink the keys, migrate, start the nodes), and say the rig runs it before each benchmark and waits for the nodes. The plan leaves open how the cadence is guaranteed, how readiness is observed, and how the unlink is reached.

## Decision

1. The command is opaque: a string the rig runs with `sh -c` and waits for. `reset::reset` runs it and then asks each node in order whether it is ready; `reset::benchmark_runs` does that once and then makes the runs of the benchmark, so the reset cannot come before each run. A run that fails ends its benchmark and names the run.
2. A command that cannot be started, that exits non-zero (the error carries the exit status) or that a signal ended, stops the run before any node is asked. The first node that does not become ready is named in the error, and the nodes after it are not asked.
3. Readiness is the node's own signal: `/readyz` on the ops port answering 200, polled a bounded number of times. The bound is a count of polls with an interval between them, never a time the test measures, so a test asserts how many times a node was asked, not how long it took.
4. The unlink is `prefix_unlink::unlink_prefix`: `SCAN` with a `MATCH` pattern in which `\\`, `*`, `?`, `[` and `]` of the prefix are escaped, and `UNLINK` of the keys that begin with the prefix as written, so a key outside the prefix cannot be unlinked even if the pattern let it through. An empty prefix is refused, because it would unlink every key. It is the step the reset command takes between stopping and migrating the nodes; the environment's script reaches it through the harness binary, and that entry point is a follow-up recorded in `docs/DEFERRED.md`.

## Consequences

A reset costs what the environment's script costs, once for each benchmark, as decision 38 says; the record states that the runs of a benchmark share a cluster. The cadence and the failures are tested with a runner and a readiness double that record the order of the events.

## Amendment

The reset is followed by a new establishing of the rig on the nodes as they are then, retried a counted number of times and bounded in time ([ADR 1209](1209-a-reset-replaces-the-nodes-so-the-remote-rig-is-established-again-after-each-one.md)); the command and every ask of a node have a bound.
