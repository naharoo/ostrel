# 0549. The failover scenarios re-point the node's Redis address and promote by REPLICAOF NO ONE, because the node follows Sentinel but a scenario cannot order Sentinel's own timers

- Status: Accepted. Amended by [0551](0551-the-sentinel-failover-scenarios-run-three-real-sentinels-over-a-primary-and-a-replica-at-quorum-2-down-after-1000-ms-and-failover-timeout-3000-ms-wait-on-every-sentinel-naming-the-replica-and-leave-the-finding-of-it-to-the-nodes.md), [0553](0553-a-redis-command-that-gave-up-waiting-replaces-its-connection-and-a-pub-sub-connection-that-stops-answering-is-reopened-so-a-node-leaves-a-primary-that-went-silent.md)
- Date: 2026-12-16

## Context

Decision 3 of the milestone says a call whose writes were replicated "completes through the promoted replica"; it does not say
how a node finds the promoted replica. What the node does today, read from the code:

- `backend.redis.mode: sentinel` with `backend.redis.sentinel` (`master_name`, `nodes`, `password_env` or `password_file`) is
  built: the settings build a Sentinel client (`RedisTarget::sentinel`), and `CommandPool` gives every connection Redis
  dropped a replacement on its next use, which goes through that client, so it asks the Sentinels for the primary again
  (`ostrel-backend-redis/src/connection.rs`). The pub/sub connections are opened by the same connector.
- Nothing in `ostrel-backend-redis` acts on a failover otherwise: there is no retry of a command that failed on a dropped
  connection (the first command on a dead connection fails and the pool replaces the connection for the next one), and no
  Sentinel subscription.
- The Redis tests run a Sentinel once: a node finds the primary through it over TLS (`tests/connect.rs`). No test moves the
  primary behind a Sentinel.

With `mode: standalone` the node holds one URL and reconnects to it; a Kubernetes Service or a Sentinel-aware proxy that
re-points that address makes the replacement connection reach the promoted replica.

## Decision

No Sentinel discovery is built or changed. The clause 7 scenarios start a replica of the cluster's Redis, make replication a
condition (a marker write followed by `WAIT 1` in one connection, never `WAIT` alone), kill the primary, promote the replica
with `REPLICAOF NO ONE`, and re-point each node's Redis relay (the relay every `redis_relay` node already has) at the
promoted replica, cutting the connections through it, which is what the endpoint of a Service does when its pod goes. The
promotion is done by the scenario and is a condition read from the replica's own `INFO replication` (`role:master`).

Real Sentinels are not used: their promotion is decided by their own timers (`down-after-milliseconds`, the failover timeout),
and a scenario cannot order what a node does against a timer it does not own without a sleep. The operations guide says that
the shape the scenarios prove is "an address that follows the primary", that `mode: sentinel` is the node's own way of finding it
and has been run only to find the primary, and that a failover behind Sentinel is not exercised end to end here.

## Consequences

The proof is of what the node does when its connections to Redis break and the address it reconnects to leads to a promoted
replica, which is what both shapes need of the node. It is not a proof that the Sentinel client of the Redis library follows a
failover; that stays a named gap in the guide and in `docs/DEFERRED.md`.

## Alternatives considered

- Real Sentinels in the harness: three containers, addresses that must be reachable from the nodes on the Docker bridge and
  a promotion time nobody orders; rejected for a test that must not depend on a timer.
- Building Sentinel following into the adapter: a feature, which the milestone does not ask for.
