# 0640. A draining node accepts for its ready grace between marking itself not ready and stopping to accept

- Status: Accepted
- Date: 2026-12-17

## Context

A drain marks the node not ready (step 1) and stops accepting connections (step 2) with nothing between them.
A Service or a load balancer withdraws an endpoint some moments after the readiness probe fails, so for that
interval it still sends connections to a node that now refuses them. The example manifests cover the gap from
outside the process with a `preStop` sleep, which an operator who does not copy the example does not have. The milestone's decision 37 builds the
in-process wait by default and keeps the reason against it as a recommendation.

## Decision

- A new key `node.ready_grace` `[SD]`, a duration, default 0. With 0 the drain is what it was: no step between
  the first two and no wait.
- With a value above 0 the drain marks the node not ready at once, then goes on accepting for `ready_grace` on
  the node's local clock (the one the stream drain grace waits on, so a scenario moves it), then stops
  accepting. The order of §6.5's steps is kept. Housekeeping and the node's lease run through the grace, as they
  do through the rest of the drain.
- `node.drain_timeout` starts when the grace ends. The shutdown therefore ends no later than `ready_grace` plus
  `drain_timeout` plus `shutdown_grace`, and `terminationGracePeriodSeconds` must cover the sum. §6.5 says so
  in a new `[SD]` sentence.
- The grace has no upper bound in the config: a value that exceeds the pod's termination grace is the
  operator's to avoid, and `config check` cannot know that period.
- A drain with a grace has one more step, `AcceptedForReadyGrace`, between the first two; a drain without a
  grace has none.
- The wait is announced under the label `ready-grace`, like the other waits of the node that a scenario moves
  the clock for.

## Consequences

- *Recommendation kept.* The `preStop` sleep covers the same interval without any code in the node and costs the
  node nothing; `ready_grace` is for deployments that cannot use it. Both together add their times.
- The scenario `ready_grace` shows a connection accepted at 1 s and refused at 3 s with a 2 s grace.
