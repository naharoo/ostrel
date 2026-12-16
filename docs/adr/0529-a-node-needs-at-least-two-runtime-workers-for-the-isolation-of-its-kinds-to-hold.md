# 0529. A node needs at least two runtime workers for the isolation of its kinds to hold

- Status: Accepted. Amends [0511](0511-each-reaper-kind-and-each-sweeper-family-runs-on-a-task-of-its-own-because-the-jitter-draw-is-sync.md)
- Date: 2026-12-15

## Context

[0511](0511-each-reaper-kind-and-each-sweeper-family-runs-on-a-task-of-its-own-because-the-jitter-draw-is-sync.md)
says the kinds run "on a runtime with workers to spare" and nothing ensures it. The binary builds a multi-thread
runtime with tokio's default worker count, which is the number of CPUs available to the process (limited by a
container's cgroup). The lease heartbeat and the cluster sampler are polled by the task that owns the housekeeping
future, not by a worker.

## Decision

No code changes. A kind whose pass blocks its thread (a synchronous section that never awaits) stops only the
worker it runs on: with N workers, N such kinds stop the rest, and with one worker a single such kind stops every
other kind. A kind that waits on the Backend never held others back. No section of a reaper or a sweeper blocks a
thread today (no blocking call or sleep outside the Backend adapters); none is made asynchronous here. The
sentence is carried for the operations guide in M6.md.

## Consequences

- The isolation is real on a node with two or more CPUs and not on one with a single CPU.
