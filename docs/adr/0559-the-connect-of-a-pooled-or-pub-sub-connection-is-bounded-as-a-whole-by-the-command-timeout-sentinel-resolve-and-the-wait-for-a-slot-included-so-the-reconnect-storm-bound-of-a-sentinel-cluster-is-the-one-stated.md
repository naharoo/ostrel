# 0559. The connect of a pooled or pub/sub connection is bounded as a whole by the command timeout, Sentinel resolve and the wait for a slot included, so the reconnect storm bound of a Sentinel cluster is the one stated

- Status: Accepted. Amends [0553](0553-a-redis-command-that-gave-up-waiting-replaces-its-connection-and-a-pub-sub-connection-that-stops-answering-is-reopened-so-a-node-leaves-a-primary-that-went-silent.md)
- Date: 2026-12-16

## Context

[0553](0553-a-redis-command-that-gave-up-waiting-replaces-its-connection-and-a-pub-sub-connection-that-stops-answering-is-reopened-so-a-node-leaves-a-primary-that-went-silent.md) says that each open of a replacing connection "is bounded by the command timeout as well". Behind Sentinel that was not true. redis-rs bounds each step of a resolve on its own (a connect of 1 s and a response of 500 ms for each Sentinel asked and for the `ROLE` of the primary), the bounds add up over the Sentinels in list order, and the node held one lock of the Sentinel client across the whole resolve, so the reconnects of all slots queued on it. With a first Sentinel on a lost host, the last of the 18 default connections was usable after roughly 18 s, and a caller that drew its slot waited for all of it. The last review of the fix rounds found it.

## Decision

The whole of `CommandPool::connection` is bounded by the command timeout: the wait for the slot's lock, the lock of the Sentinel client, the resolve through the Sentinels and the connect to the primary. A connect that is given up is dropped, so it holds neither the lock of the Sentinel client nor the slot, and fails as `NotExecuted` (`connection_unavailable`), which is true because nothing was sent. The open of a pub/sub connection (`PushConnector::open`) has the same bound. Both are `tokio::time::timeout` over the adapter's own configured command timeout, the bound every command of the adapter already has; the adapter decides no retry and computes no other timeout. The connects at startup are not bounded by it: a node that cannot reach Redis fails at startup with redis-rs's own errors.

The storm bound of 0553 is restated truthfully for both modes, with this decision: a slot is replaced at most once per command timeout; at most `pool_size` plus `pubsub_connections` connections open per command timeout; and each open, and every caller's wait for a connection, ends within one command timeout, behind Sentinel too. A caller that waits for a slot being replaced waits at most one command timeout in all, not one for the replacement ahead of it and one of its own. The lock of the Sentinel client is not held across a resolve for longer than that bound by any one holder, so a Sentinel that accepts and never answers costs each slot's reconnect one command timeout, in parallel with the others, not the sum of all.

A resolve once for a wave of reconnects is not done: the primary a resolve names is read again for each connection by design, which is what makes a failover followed.

## Consequences

A Sentinel cluster whose first Sentinel went silent no longer holds the callers of the Backend for longer than a command timeout for a connection; a reconnect that is given up is tried again by the next command, which is what 0553 already did for a failed connect. A command that needs a replaced connection can fail `NotExecuted` at one command timeout where it waited longer before. A test holds a Sentinel that accepts and never answers and reads each caller's wait on the paused clock: one slot, two slots at once, two callers on one slot, and the pub/sub open.
