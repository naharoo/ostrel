# 1576. The node counts why a local seat was refused, by reason

- Status: Accepted. Builds on [0708](0708-a-session-of-the-node-takes-a-seat-the-dispatch-claims-for-and-a-dispatch-counts-as-local-only-when-the-combined-step-claimed.md)
- Date: 2026-12-30

## Context

`ostrel_dispatch_local_total` and `ostrel_dispatch_remote_total` give the hit rate of the node's steering, and nothing says why a dispatch missed: no seat of the group serves the op, every seat was full, or a seat had room and its registration no credit (a claim of its Session may hold them, `promise_all`). The benchmark record of the sharded claim path found the fast path in 20.6 % of lone calls on one shard and 1–2 % on four, and could not tell the three apart, which decides whether `promise_all` or the shape of the seats is the cause. The orchestrator of the run that built it chose a metric over a bench-only counter (decision O34 of that run).

## Decision

- `LocalSeats::reserve` counts each refusal once, under the reason that decided it, and `LocalSeats::refusals` reads the counts.
  - `no_seat`: no seat of the group serves the op.
  - `no_room`: seats serve it and none could take a delivery, each being full or its Session having stopped reading.
  - `no_credit`: at least one seat could take a delivery and its registration had no credit for one, whatever the other seats lacked.
- `ostrel_dispatch_local_refusals_total{reason,node}` exposes them, the three reasons shown from the start at zero and always in the same order. The node reads the counts of its `LocalSeats` when the endpoint is scraped (a collector), so the dispatch path pays one increment under the lock it already holds and no metric lookup.
- A reservation that found a seat counts nothing. A refusal that ends in a plain dispatch counts once per reservation, which is once per dispatch of a unicast call that has a local step.

## Consequences

`no_credit` against `no_room` tells whether claims holding credits or full seats cost the fast path. The counts reset with the node. The label set is closed, so the metric adds three series.
