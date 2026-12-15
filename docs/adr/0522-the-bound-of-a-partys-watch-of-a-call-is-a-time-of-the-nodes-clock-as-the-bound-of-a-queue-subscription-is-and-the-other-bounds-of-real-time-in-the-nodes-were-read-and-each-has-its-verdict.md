# 0522. The bound of a party's watch of a call is a time of the node's clock, as the bound of a queue subscription is, and the other bounds of real time in the nodes were read and each has its verdict

- Status: Accepted. Amends [0520](0520-the-bound-of-a-registrations-queue-subscription-is-a-time-of-the-nodes-clock-so-a-node-whose-clock-a-scenario-moves-waits-for-the-backend-until-the-scenario-moves-it.md)
- Date: 2026-12-15

## Context

[0520](0520-the-bound-of-a-registrations-queue-subscription-is-a-time-of-the-nodes-clock-so-a-node-whose-clock-a-scenario-moves-waits-for-the-backend-until-the-scenario-moves-it.md) put the 250 ms bound of a registration's queue subscription on the node's clock and left the same bound on a party's watch of a call (`CallWatch::OPEN_BOUND`) as a row of `DEFERRED.md`. `CallWatch::open` raced `tokio::time::timeout`, real time: on a node whose clock a scenario moves, a slow subscribe made the party poll at an interval only that clock makes come.

## Decision

`CallWatch::open` takes the clock it reads and waits for the Backend on a sleep of it (`instant_after` and `Clock::sleep_until`, as the queue wakes do); `Attachments`, which already holds the node's clock, passes it. No second clock and no new seam. A real node gives up after the same 250 ms; a node whose clock is moved by hand gives up when the clock reaches the bound, and waits for a slow subscribe until then.

The non-test code of `crates/` was searched for every other real-time wait (`tokio::time::timeout`, `sleep`, `interval`, `Instant::now`) outside the `Clock` adapters. Each one, with its verdict:

- Evaluation budget of CEL (`ostrel-auth` `cel/budget.rs`): real time is right; it bounds the CPU an expression may take, not a thing a node owes.
- Redis resubscribe back-off (`ostrel-backend-redis` `notifications.rs`): real time is right; it paces reconnects of a socket, and the hint it restores is only a hint.
- Offset refresh of the node's clock (`node_clock.rs`, `follow` and its failed-read delay): real time is right; it reads the Backend's clock against the local one, and a scenario forces a refresh through the `test-clock` hooks.
- `Waits::on_runtime`: a seam the composition root replaces with waits on the node's clock; only tests that run on the runtime's paused time use it.
- The refusal log's process clock (`user_auth.rs`): a default a dev or embedded node keeps, a row of `DEFERRED.md` already.
- Drain, shutdown grace and the writes' end (`ostrel` `node/drain.rs`, `writes_end.rs`, `startup.rs`), the restart pacing of the node's loops (`kind_tasks.rs`), the telemetry flush and export (`node_spans.rs`, `span_export.rs`), the duration of a Backend call (`metered_backend.rs`) and `ostrel ctl login`: real time is right; they bound how long a process takes to stop, report or wait for an operator, and decide nothing about a call.
- The SDK's time adapter, the testkit's drive tick and `FAILURE_BOUND` of the HTTP edge's test support: they are the real clock of a party, or test harness.

None else is of the class this fixes: a bound that decides what a node does with a call or a registration while its clock stands still.

## Consequences

A subscribe that never answers, on a node whose clock never moves, is never given up, as for the queue watch. The existing test that asserted the real-time bound (a subscription that never answers leaves a watch that polls) is replaced by the test of the clock reaching the bound, with the same assertions on the watch, and another (a watch the Backend did not open in time holds no mark) moves the clock by the bound.
