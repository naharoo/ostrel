# 1500. The roadmap continues past M13 with M14, sharding the Backend

- Status: Accepted. Amends [0040](0040-delivery-workflow.md) and [1400](1400-the-roadmap-continues-past-m12-with-m13-backend-efficiency.md): `docs/milestones/` lives until M14 and M15 are delivered; M13-5 moves into M14. Amended by [1522](1522-a-node-is-ready-while-its-home-shard-answers-and-shows-each-shards-health.md): the readiness rule
- Date: 2026-12-27

## Context

M13 lowered the Backend's cost per call and measured it on the local rig ([optimisation-2026-12](../benchmarks/optimisation-2026-12.md)). The connections target is met locally (20 000 held, none lost). The unary gap is not: at 256 calls in flight a node completes 822 unary calls/s against the 5 000 per 2-vCPU node of [ADR 0028](0028-performance-targets.md), and the p99 added latency at one call in flight is 5.95 ms against 5 ms. The Redis time per call fell and the rate at 64 in flight rose, but a Valkey instance serves its commands on one engine thread, and at about nine scripts per unary call that thread was the ceiling every cell of [aws-2026-12-23](../benchmarks/aws-2026-12-23.md) hit first. Cheaper scripts lower the cost per call but not the number of threads; more instances raise it.

[ADR 1400](1400-the-roadmap-continues-past-m12-with-m13-backend-efficiency.md) left sharding as the lever to take if the remaining gap is the single engine thread, and M13's amendment made it the candidate scope of M14. The maintainer decided the shape in a planning session on 2026-12-27.

## Decision

The roadmap continues with **M14, "Sharding the Backend"**, decided by the maintainer on 2026-12-27. The plan is [`docs/milestones/M14.md`](https://github.com/naharoo/ostrel/blob/e281f0b04/docs/milestones/M14.md), which maps every decision of the session.

- **Ostrel owns the slot map over N plain Valkey or Redis instances.** It is not Redis Cluster: the slot-ownership and routing machinery is what the native Backend of [M15](../milestones/M15.md) reuses, and the cost, Redis Cluster's own failover, is accepted. M14 is a restructuring plus a sharded adapter, measured; no sharded Postgres.
- **The shard key** is a hash of the idempotency key when the call has one, else of the call id. A call's record, results and dedup record live on one shard, so the dedup check and the creation of the call stay one atomic step. The slot (1 024, fixed; a static shard count per deployment) is encoded in the random bits of the call id's UUIDv7, which keeps the `c_` form and the time order; `LAYOUT_VERSION` is raised with no shim, as Ostrel has no deployed users. Live resharding is out of M14.
- **Group limits and exact quotas** are enforced by a **reservation** against one designated shard of the limit, then create or claim; claims are atomic within a shard's sub-queue. Operations with no limit never touch the designated shard and scale with the shard count. No distributed counters.
- **A crash may leave a limit briefly too strict, never exceeded**: a stranded reservation holds its slot until its short lease lapses. "Never exceeded" is the invariant; "never under-admits" is explicitly not one. Reclaimed reservations are a metric.
- **Everything lives below the `Backend` port.** Each method stays one logical transition, safe to retry; the reservation orchestration is adapter-internal. One bounded port change follows from per-shard time: `NewCall` carries durations and `admit` stamps `admitted_at`, `deadline` and `wait_until` on the call's shard and returns them, so no absolute time computed on a node is ever stored on a shard; `ostrel-core`'s admission adapts to the signature mechanically, with no new business rule. The slot, routing and reservation machinery is shared production code used by the Redis adapter and by a sharded in-memory **test vehicle** (not a `backend.kind`) with injectable fault and divergent-clock seams.
- **One Redis adapter**, generalised to a list of shard endpoints; one endpoint is exactly today's behaviour. The existing conformance catalogue, unmodified, must pass on the sharded adapters.
- **Two rules of the spec are amended, explicitly:** §19.1 rule 1 ("one atomic state transition per method") and §26.3 (exact quotas enforced atomically inside `admit`). Each step stays atomic on its shard; a limited `admit` or claim composes a reservation and a call-shard step, idempotent and safe to retry. "Never exceeded" is unweakened; "may briefly under-admit after a crash" is the recorded trade.
- **Time is per shard (R4 amended):** every comparison happens on the shard that holds the state compared, and no transition compares times read from two shards; the conformance suite pins it with divergent shard clocks.
- **A shard down is a scoped unavailability**, as a Redis outage is today (safe to retry, pessimistic); there is no Ostrel-driven failover in M14. Metrics gain a `shard` label, the control plane lists shards, and a node is unready only when every shard is unreachable (amended: see the note at the end).
- **Measurement** pins the node at 2 CPUs, each shard at 2 vCPU and 3 GiB, and sweeps 1, 2 and 4 shards against the local M13 record. Gates: 5 000 unary calls/s per node at some measured N, no regression at 20 000 held connections, and the p99 added latency measured against 5 ms. The scaling curve is reported, not gated.
- **M13-5, the AWS run, is postponed into M14's closing package** at the maintainer's direction: one run on the released image measures M13 and M14 together; the maintainer releases and applies, an agent never does. M14's baseline is the local M13 record, not an AWS figure.
- **M15, the native Backend, is planned now and gated on a prototype** by [ADR 1600](1600-the-roadmap-continues-past-m14-with-m15-the-native-backend.md). Rule R2 and [0009](0009-clustering-and-backend.md) are amended by M15, not M14: M14's shards are external engine instances.
- The plans, this ADR and the milestone bookkeeping travel in the same pull request as M14's implementation. M14's implementation ADRs start at 1501.

## Consequences

Unary throughput can scale with the shard count where operations carry no group limit, and a deployment buys that with more Valkey or Redis instances. Operations with a group limit or exact quota pay one extra hop to the designated shard and, after a crash, may be admitted too strictly for the length of a reservation lease. A shard that is down takes its slots with it until the operator restores it; availability per shard is the operator's choice of a replicated Valkey or Redis deployment.

Changing the shard count is a layout change: a new `LAYOUT_VERSION`, drain and redeploy. R4 and the glossary change, and §19 gains the reservation rule.

Sharding removes the Backend's one-thread ceiling and nothing else. Cheaper scripts already raised the rate where the Backend was the limit (64 in flight, 766.2 to 1 168.5 calls/s), and at 256 in flight the M13 record already finds the node's own CPU the limit: "the 2-CPU node is, and the rate there is bounded by it". Whether the node bounds the rate below 5 000 is the open question M14 measures; a rough division of the node CPU per call (1 105 to 1 350 µs) by two CPUs suggests 1 500 to 1 800 calls/s, an optimistic derived figure, not a finding. The gates of M14 are real gates: a missed one fails the milestone unless the maintainer waives it.

## Alternatives considered

- **Redis Cluster.** Rejected: it hands slot ownership, routing and failover to Redis, and none of that is reusable by a native Backend.
- **Distributed counters for group limits and quotas.** Rejected: a counter split over shards cannot promise "never exceeded" without coordination on every admission; a reservation against one designated shard keeps the invariant and costs only limited operations.
- **Restructuring without a sharded adapter.** Rejected: it would leave the target unmeasured; the sharded adapter is the proof the restructuring is right.
- **Sharded Postgres.** Out of M14: the Postgres adapter is round-trip-bound, not engine-thread-bound ([optimisation-2026-12](../benchmarks/optimisation-2026-12.md)).
- **A thinner Backend port.** Already rejected by M13's amendment.

## Amendment 2026-12-29

The readiness rule above is superseded by [ADR 1522](1522-a-node-is-ready-while-its-home-shard-answers-and-shows-each-shards-health.md): a node is ready while its home shard answers and unready exactly when it does not, because the node heartbeat, the contracts and the members live on the home shard. A down shard other than the home shard still never makes a node unready. The text above stays as the plan was approved; the maintainer is asked to accept the change.
