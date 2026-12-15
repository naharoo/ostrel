# 0511. Each reaper kind and each sweeper family runs on a task of its own, because the jitter draw is Sync

- Status: Accepted. Amends [0077](0077-core-reapers-sweepers-and-the-node-lease.md). Amended by [0529](0529-a-node-needs-at-least-two-runtime-workers-for-the-isolation-of-its-kinds-to-hold.md)
- Date: 2026-12-15

## Context

[0077](0077-core-reapers-sweepers-and-the-node-lease.md) says a node starts one loop per reaper kind and that
the binary owns the tasks. The node ran them interleaved on one task instead, because `Reapers` and `Sweepers`
were neither `Send` nor `Sync`. The cause was one field: `IntervalJitter` held its draw as a plain
`&dyn Fn(NonZeroU64) -> u64`, which is not `Sync`, so a shared reference to it could not be sent. Every other
draw the dispatcher holds (group, backoff, span ids) already required `Sync`. A section of one kind that does not
await (a blocking call, a slow handler) therefore stopped every other kind, the node lease's renewal and the
cluster sampler with it.

## Decision

`IntervalJitter::below` is `&(dyn Fn(NonZeroU64) -> u64 + Sync)`. Nothing else changed in `Reapers` or
`Sweepers`, no `unsafe` was added, and there is no `LocalSet` and no thread per kind. The node starts one tracked
task for each of the eleven reaper kinds and each of the nine record families, each with its own interval wait and
its own jitter draw, on a runtime with workers to spare. Per-kind state stays per kind (`held` is keyed by kind);
the claim counter is atomic and shared.

## Consequences

- A pass that holds its thread delays no other kind, the lease renewal or the sampler; tests block a thread in one
  kind's claim and show the rest pass.
- Two tests that counted draws in a `Cell` count them in an atomic and a mutex; their assertions are unchanged.
- The node lease, the sampler, the contract follower and the other loops still interleave on the task that polls
  the housekeeping future; they await and do not block.
