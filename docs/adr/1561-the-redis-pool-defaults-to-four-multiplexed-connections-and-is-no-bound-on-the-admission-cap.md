# 1561. The Redis pool defaults to four multiplexed connections and is no bound on the admission cap

- Status: Accepted. Amends [1415](1415-a-node-paces-admissions-by-a-bounded-queue-and-an-in-flight-cap-on-admission-tries.md)
- Date: 2026-12-29

## Context

`backend.redis.pool_size` was 16, a number carried over from the Postgres pool, where each connection runs one command at a time. A Redis connection is multiplexed: it carries many commands at once, and the server runs one command at a time whatever the connections. More connections therefore cost more small writes for the same scripts.

The research round (`benchmarks/deferrals-research.md`, "`pool_size` matrix") measured `unary` at 1, 64 and 256 calls in flight, three alternating rounds a size on the same rig, in calls a second:

| pool_size | 1 in flight | 64 in flight | 256 in flight |
|---|---|---|---|
| 1 | 341-367 | 1415-1453 | 839-873 |
| 2 | 368-385 | 1376-1455 | 842-875 |
| 4 | 365-381 | 1355-1490 | 819-865 |
| 8 | 369-381 | 1263-1336 | 829-856 |
| 16 | 340-351 | 1194-1256 | 841-876 |

A pool of 1 to 4 gives 18 % more calls a second at 64 in flight than 16, and p50 from 50-53 ms to 43-46 ms; 16 is 5 % below the smaller sizes at one in flight; nothing separates the sizes at 256.

[1415](1415-a-node-paces-admissions-by-a-bounded-queue-and-an-in-flight-cap-on-admission-tries.md) told an operator to keep `node.admission_max_in_flight` under the Backend's `pool_size`. With a default of 4 and a cap of 128 that advice would be broken by the defaults, and for Redis it never described a bound: the cap counts tries, not connections.

## Decision

- The default of `backend.redis.pool_size` is 4. One was not chosen, because a pool of one is a single point of a connection lost and replaced, and the failover refusals are at most one for each slot ([0552](0552-a-nodes-connection-to-a-replaced-primary-fails-once-per-pool-slot-a-result-reported-into-a-failover-is-delivered-again-at-the-next-heartbeat-and-a-partys-window-is-the-outage.md)), which a pool of 4 keeps small. The range of the key is unchanged: at least 1.
- `backend.postgres.pool_size` stays 16.
- The advice of keeping `node.admission_max_in_flight` under the pool is for Postgres only; it says so, and says that a Redis pool size is no bound on it. The spec, the guide and the skill are updated in the same change.

## Consequences

A node opens fewer connections to Redis, and the `maxclients` an operator sizes for shrinks with it. An operator who set the key is unaffected. A deployment that depended on 16 and measures better there sets it.

## Alternatives considered

- A default of 1 or 2: no more throughput than 4 inside the noise of the matrix, and the loss of a connection costs a larger share of the node's commands.
- Keeping 16 and documenting 4: a default that the measurement shows slower is the one most nodes would run.
