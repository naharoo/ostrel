# 0553. A Redis command that gave up waiting replaces its connection, and a pub/sub connection that stops answering is reopened, so a node leaves a primary that went silent

- Status: Accepted. Amends [0549](0549-the-failover-scenarios-re-point-the-nodes-redis-address-and-promote-by-replicaof-no-one-because-the-node-follows-sentinel-but-a-scenario-cannot-order-sentinels-own-timers.md), [0550](0550-a-call-survives-a-redis-failover-when-every-write-of-it-was-replicated-before-the-primary-was-lost-and-the-failover-scenarios-read-it-after-the-nodes-reach-the-promoted-replica.md). Amended by [0559](0559-the-connect-of-a-pooled-or-pub-sub-connection-is-bounded-as-a-whole-by-the-command-timeout-sentinel-resolve-and-the-wait-for-a-slot-included-so-the-reconnect-storm-bound-of-a-sentinel-cluster-is-the-one-stated.md), [0561](0561-the-pub-sub-ping-the-generation-guard-and-the-drains-abandoned-pass-are-tested-for-what-each-rule-says-the-open-bounds-wait-through-wait-on-and-an-aborted-reaper-pass-starts-no-backend-call.md)
- Date: 2026-12-16

## Context

A review found that a node never left a Redis primary that stopped answering without closing its connections (a lost host,
a partition, an address that goes quiet). The pool replaced a connection only after a failure the Redis client calls
unrecoverable (a dropped or reset connection). A command that ends by the command timeout was not one, so the pool kept the
connection and every later command on it ended by its timeout again, until the kernel gave up retransmitting, which is
about fifteen minutes on Linux defaults. `mode: standalone` never reached the moved address and `mode: sentinel` never asked
the Sentinels. The pub/sub connections had the same exposure in a worse form: a subscribed connection sends nothing, so
nothing ever timed out and no drop was ever reported.

The failover scenarios of [0549](0549-the-failover-scenarios-re-point-the-nodes-redis-address-and-promote-by-replicaof-no-one-because-the-node-follows-sentinel-but-a-scenario-cannot-order-sentinels-own-timers.md)
cut the connections through the relay, and the ADR called that "what the endpoint of a Service does when its pod goes". It
is not: a Service stops sending new connections to a gone endpoint, and established flows to it are black-holed or answered by
an ICMP error. The scenarios proved the node follows a primary whose connections are reset, not one that goes silent.

## Decision

**A command that ends by the command timeout discards its pooled connection.** The next command on that slot opens a new
connection (behind Sentinel, through the Sentinels again). This is connection handling and not a retry: the adapter repeats no
command and decides no retry, and the timed-out command's outcome stays unknown (`Ambiguous`) to its caller exactly as before.
A reply the server refuses (`WRONGTYPE`, `NOSCRIPT`) says nothing of the connection and keeps it.

**Each slot counts its connections, and a discard names the one it was lent.** A command that ran on a connection the pool has
already replaced fails late and must not discard its healthy successor, so a discard of a superseded connection does nothing.

**A pub/sub connection is checked by a `PING` every command timeout, which has the command timeout to be answered.** A failed
`PING` counts as a drop: the task that owns the connection reopens it as it does on a reported drop, and subscribes again to
every channel an open subscription holds. A peer that goes silent is therefore left within two command timeouts.

**Reconnect storm.** A slow but healthy Redis under load now sheds the connection of each command that times out. What bounds
it: a slot holds one connection, so the commands that time out on it together replace it once (the generation count); a slot is
replaced at most once per command timeout, the time a command waits before it fails; the number of connections is `pool_size`
plus `pubsub_connections`, so at most that many connections open per command timeout (18 per 2 s by default per node); and each
open is bounded by the command timeout as well. A Redis that is slow enough to time out every command is already failing every
command; the reconnects add one connect per slot per timeout to that. They cost a new connection, not a command.

**TCP keepalive and `TCP_USER_TIMEOUT` are not set.** redis 1.8.3 takes them as `TcpSettings` on the client, and keepalive
needs `socket2::TcpKeepalive` to be built, which makes `socket2` a direct dependency. A new dependency is the maintainer's
decision, so it is named for the maintainer in the milestone record. The timeout and the `PING` need neither and cover both the
command and the pub/sub connections.

**Scenario.** The failover scenario that does not reset a connection: the relay swallows what the open connections carry
(the primary stops answering, nothing closes), the replica is promoted, the relay leads new connections to it, and the nodes
run with a command timeout of 5 s. Every node leaves the silent primary; the call, whose writes were replicated, completes once.

The failover scenarios that cut connections stay: they prove the node follows a primary whose connections are reset, which is a
different case. §22.6 and the guide say what each proves.

## Consequences

A failover to a primary that went silent costs each node one command timeout, per slot, before it reaches the new primary; the
guide says so. A pub/sub connection that is reopened loses what was published while it was down, as for any reopen.
`PING` on a healthy pub/sub connection costs one round trip per command timeout per connection.
A failed `PING` and a reported drop can both signal the same connection once, which reopens it once more than needed.

## Alternatives considered

- Keepalive and `TCP_USER_TIMEOUT` alone: kernel-timed (minutes by default), a new dependency for the keepalive, and silent on
  a platform that lacks them.
- Discarding every slot when one times out: a reconnect per slot for one slow command.
- Repeating the timed-out command on the new connection: a decision about execution that belongs above the adapter.
