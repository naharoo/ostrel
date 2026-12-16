# 0551. The Sentinel failover scenarios run three real Sentinels over a primary and a replica at quorum 2, down-after 1000 ms and failover-timeout 3000 ms, wait on every Sentinel naming the replica, and leave the finding of it to the nodes

- Status: Accepted. Amends [0549](0549-the-failover-scenarios-re-point-the-nodes-redis-address-and-promote-by-replicaof-no-one-because-the-node-follows-sentinel-but-a-scenario-cannot-order-sentinels-own-timers.md)
- Date: 2026-12-16

## Context

[ADR 0549](0549-the-failover-scenarios-re-point-the-nodes-redis-address-and-promote-by-replicaof-no-one-because-the-node-follows-sentinel-but-a-scenario-cannot-order-sentinels-own-timers.md)
re-pointed a relay at a hand-promoted replica because a Sentinel's promotion time is its own, and left `backend.redis.mode: sentinel`
never run through a failover. A Sentinel's election is real seconds, which is a condition to wait on, not a reason to leave
the mode unrun.

## Decision

The harness starts a replica and three Sentinels (`ostrel-e2e`: `sentinel`) in the containers' own network, each watching the
primary with quorum 2, `down-after-milliseconds` 1000 and `failover-timeout` 3000, and puts the nodes in `mode: sentinel`
with the Sentinels' addresses. Nothing is re-pointed by the scenario. It waits on a condition, every Sentinel answering
`SENTINEL get-master-addr-by-name` with the replica's address, with a bound of three times the harness's `GRACE`, and
before the failover on every Sentinel knowing the replica and the other two and seeing the primary up. The values are the shortest
that stayed reliable: a Sentinel pings once a second at this setting, and the election after the primary is lost took about
2.5 s from the kill to the nodes' pub/sub connection reopening through the Sentinels, 13 s for the whole scenario.

The nodes find the new primary by themselves. Their logs say how: the pub/sub connection drops when the primary is killed, and
reopening it is retried at 100, 200, 400 and 800 ms; the Sentinel client answers `MasterNameNotFoundBySentinel` while the
Sentinels have no primary to name, and the connection reopens once they name the replica. The command connections take the
same path (`CommandPool::connection` replaces a slot through the Sentinels), which no log line records.

The addresses the Sentinels name are those a container has on the network the harness's containers share, so the scenarios run where
the node processes can reach a container by that address: in the build container, as the existing replica already is.

A killed server keeps its address. The first whole `m6_acceptance` runs failed in five of eight runs, in the Sentinel scenarios
and in the replica scenario of ADR 0549 that ran beside them: the harness killed a primary by stopping its container, a stopped
container gives its address up, and a container another test started took it; the replica of the killed primary reconnected to
it, was resynced from it and lost its data (its log: `Reconnecting to MASTER`, `Full resync`, and the Sentinels' `+reboot
master`), and the primary of the other test counted a replica that was not its own. `Redis::kill` now kills the server's process
and leaves the container, which runs the server as a child of a shell that outlives it; it answers once the server refuses a
`PING`. Three whole runs after it passed.

## Consequences

Clause 7 is shown on a primary, a replica and Sentinels, with a mutation that fails it (the pool no longer replaces a connection
Redis closed: the nodes never leave the dead one). The scenarios of 0549 stay: they show the fixed-address shape a Service or a
proxy gives. Valkey's Sentinel is not run.

## Alternatives considered

- A Sentinel timing below 1000 ms: Sentinel pings at the value then, and the election gets less reliable, not shorter.
- Addressing the Sentinels through the host's mapped ports: the primary they name is a network address, so the nodes reach
  it there anyway.
