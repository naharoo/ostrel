# 1216. The remote rig's re-establishing is tested through the access it is given, and the processes of a test or a reset are ended as a group by the kill program

- Status: Accepted
- Date: 2026-12-22

## Context

The first proof of [ADR 1209](1209-a-reset-replaces-the-nodes-so-the-remote-rig-is-established-again-after-each-one.md) built a new rig from a counter, which shows only that the cadence uses what the reset returns. And the cleanup of the end-to-end tests ran `kill -0 -- -N` through `sh`, which on Linux is dash, whose builtin rejects `--`: the check always said the group was empty and the kill never ran. The leak is the class [M10](https://github.com/naharoo/ostrel/blob/2d0968ab6/docs/milestones/M10.md) already paid for.

## Decision

1. **A seam under the establishing.** `cloud::Cloud::try_connect` asks everything outside the rig through `Access` (resolve, ready, metrics, the control token, a caller). Its tests drive it with nodes that a reset replaces, and show that after the replacement the name is resolved again, every ask goes to the new addresses, the version check of a new node outside the window refuses it by its new address, the token is taken again and a caller is rebuilt for each node. As a mutant, a `Cloud` that keeps the first generation's addresses fails two of the five.
2. **The expected node count is an input** (`--expected-nodes`, three by default for a name, the listed count otherwise), and the table header names no address: addresses of tasks a reset destroyed are not the record's.
3. **Groups are ended by the program, never through a shell.** `process_group::Group` runs `kill` directly. A check that could not be made reads as a group not empty, a group a check found empty is never signalled (its number may be another process's), and the drop kills what is left. It was run in the Linux container, where the old form reads a living group as empty.
4. **A reset's bound ends its whole group.** `ShellReset` runs the command in a process group of its own and kills the group when the bound passes or its future is dropped; the readiness client has no fallback without a timeout.
5. **The seam tests scan every module the remote run reaches**, read from the `mod` lines of `main.rs` without the local rig, the decomposition and the local `connections` body (which reads a node's `/proc`), and refuse any path to a process type outside the reset module, whatever it is renamed to on import.

## Consequences

A group a test leaves behind as a zombie (an orphan nobody reaps, as in a container whose first process does not reap) still reads as not empty. The end-to-end tests do not start orphans. A reset that really replaces nodes has still not run against real nodes.
