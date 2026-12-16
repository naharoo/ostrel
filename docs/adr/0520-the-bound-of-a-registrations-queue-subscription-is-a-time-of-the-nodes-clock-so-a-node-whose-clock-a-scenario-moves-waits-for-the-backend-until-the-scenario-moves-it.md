# 0520. The bound of a registration's queue subscription is a time of the node's clock, so a node whose clock a scenario moves waits for the Backend until the scenario moves it

- Status: Accepted. Amended by [0522](0522-the-bound-of-a-partys-watch-of-a-call-is-a-time-of-the-nodes-clock-as-the-bound-of-a-queue-subscription-is-and-the-other-bounds-of-real-time-in-the-nodes-were-read-and-each-has-its-verdict.md)
- Date: 2026-12-15

## Context

A registration's queue watch asks the Backend to subscribe the node to its queues and gives up after 250 ms (`QueueWatch::OPEN_BOUND`), after which the registration claims at its claim tick. The bound was `tokio::time::timeout`, real time. `chaos_local_quotas::call_rate::seed_3` failed once: under load the subscribe took longer than 250 ms at the start of the test, the Responder fell back to its claim tick, a wait on the cluster's manual clock which stands still between the moves a scenario makes, and the admitted call was never claimed. A real-time quantity that decides what a node does inside a manual-clock scenario is what the deterministic-tests rule forbids.

## Decision

The bound is a sleep on the node's clock, the one the queue wakes already hold for their held wakes. On a real node that is the same 250 ms. On a node whose clock a scenario moves, the open waits for the Backend until the scenario moves the clock by the bound, so the fallback to polling happens when the scenario decides, and a subscribe that is only slow is waited for.

The failure is not the same defect as the stalled renewals of the completeness scenario (a Responder the harness had killed, and a heartbeat step with no bound): there a step lacked a bound; here a bound was on the wrong clock. They have in common only that a slow Backend step must never silently stop a node doing what it owes.

## Consequences

A subscribe that never answers, on a node whose clock never moves, is never given up. Only a scenario can have that node, and a real node's clock moves. The same bound on a party's watch of a call (`CallWatch::OPEN_BOUND`) is left, as a row of `DEFERRED.md`.
