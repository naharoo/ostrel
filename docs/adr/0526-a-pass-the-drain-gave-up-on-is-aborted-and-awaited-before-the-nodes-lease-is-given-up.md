# 0526. A pass the drain gave up on is aborted and awaited before the node's lease is given up

- Status: Accepted. Amends [0512](0512-the-tasks-of-the-kinds-belong-to-the-housekeeping-loops-so-the-drain-keeps-what-it-guaranteed-about-a-pass-in-flight.md). Amended by [0561](0561-the-pub-sub-ping-the-generation-guard-and-the-drains-abandoned-pass-are-tested-for-what-each-rule-says-the-open-bounds-wait-through-wait-on-and-an-aborted-reaper-pass-starts-no-backend-call.md)
- Date: 2026-12-15

## Context

[0512](0512-the-tasks-of-the-kinds-belong-to-the-housekeeping-loops-so-the-drain-keeps-what-it-guaranteed-about-a-pass-in-flight.md)
says that what outlasts the drain timeout is abandoned by dropping the housekeeping future, which aborts every task.
The drain does not drop it: the future is pinned by the node's run and is dropped only after the lease was given
up, the spans flushed, the ops port stopped and the audit log finished. Before the kinds had tasks, an abandoned
pass was frozen at an await point. Now its task keeps running on the workers, so it can finish its handler steps
and release its claim while and after the node leaves the cluster, which the drain's own contract (nothing the node
still did looks like the work of one that left) forbids.

## Decision

When the drain gives up on the housekeeping, before it takes any later step, it tells the tasks of the kinds to
abort and waits for them to end, for at most one second. Each node's kind supervisor (`run_kinds`) aborts every task
it holds, joins them and answers; the drain polls the housekeeping future meanwhile so that the supervisor runs.
A switch with no kinds on it (a drain whose loops never ran the supervisor) does not wait. Only then are the
writes ended, the spans flushed and the lease given up. Dropping the future still aborts the tasks.

## Consequences

- The order the drain states holds on the path it exists for: an abandoned pass makes no Backend call after the
  drain moved on. A test releases a held pass after the drain returned, with the loops still held, and counts the
  Backend calls it makes (none).
- A claim an abandoned pass held is released by the claim ttl, as before.
- A task that does not end within the second (a section that blocks its thread) is said once at `warn`; the drain
  goes on.
- "Abandoned with the loops" in M6.md reads "aborted and awaited before the lease is given up".
