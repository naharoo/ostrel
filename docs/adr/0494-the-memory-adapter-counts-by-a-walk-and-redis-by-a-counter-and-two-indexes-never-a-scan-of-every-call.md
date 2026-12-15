# 0494. The memory adapter counts by a walk and Redis by a counter and two indexes, never a scan of every call

- Status: Accepted. Amended by [0499](0499-the-calls-in-flight-are-an-index-the-reads-reconcile-so-a-drift-of-the-count-lasts-one-round.md), [0502](0502-the-cost-of-the-redis-read-is-one-hash-read-per-registration-and-op-it-writes-and-the-node-label-is-the-codes-choice.md)
- Date: 2026-12-15

## Context

`cluster_counts` is read on a timer by the holder. The memory adapter has all of its state in one lock; the Redis adapter must not scan every call that exists, and the number of calls is unbounded where the number of live registrations is not.

## Decision

Memory: a walk under its lock of the non-terminal, unexpired calls (op by op), the queues' lengths and the live registrations. Nothing is kept for the purpose.

Redis, one script `cluster_counts`, with the bookkeeping the transitions already pay for:

- Calls in flight: a hash `count:in_flight` (op to count), incremented by `admit` in the step that adds the call to `calls:active` (`ZADD NX`, so a replay adds nothing) and decremented by the one step that removes it, the end of the call. A count that is not above zero is deleted, so a call an older node admitted never leaves a count below zero. Cost of the read: one `HGETALL`, as many fields as ops with a call in flight.
- Queue depth: a set `index:queues` of the queues that were ever enqueued to, added to by the two steps that add an invocation to a queue (a dispatch or redelivery, and a reselection). The count is `ZCARD` of each indexed queue; a queue found empty is dropped from the index. Cost: one `ZCARD` per non-empty queue.
- Registrations and credits: a set `index:member_ops` of the ops with members, added to by the step that indexes a registration (register and renew) and removed from by the steps that remove a member (deregister, sweep, re-registration) once an op has none. The read prunes the members whose lease has ended, as `members` does, and reads each live registration once. Cost: one hash read per live registration, which is bounded by the responders connected and not by calls.

The layout version stays 2. Every addition is a key an older node never reads or writes. During a rolling upgrade the counts are exact only once every node maintains them: a call an older node admitted is not counted and its end leaves no count below zero, and a queue only an older node enqueued to is not indexed until a newer node enqueues to it; the gauges are low, never high, until the cluster has been upgraded.

Mutation: the script that ends a call, with the decrement taken out, fails F395, F396 and F400 and the counter test of the adapter.

## Consequences

Every admission and end of a call costs one more `HINCRBY`; a dispatch one more `SADD`; a registration one more `SADD` per op. The read costs a number of commands that grows with ops, queues and live registrations and never with calls.
