# 0555. A call whose writes were replicated in part is the call as the promoted primary has it

- Status: Accepted. Amends [0550](0550-a-call-survives-a-redis-failover-when-every-write-of-it-was-replicated-before-the-primary-was-lost-and-the-failover-scenarios-read-it-after-the-nodes-reach-the-promoted-replica.md). Amended by [0784](0784-the-attempt-a-promoted-replica-still-holds-ends-by-its-lease-as-lost-or-redelivered-and-the-scenario-runs-it.md)
- Date: 2026-12-16

## Context

The sentence this ADR amends says a call survives a failover if every write of it was replicated, and a call none of whose
writes were replicated is unknown. Redis replication is asynchronous, so the likely case is in between: the early writes of a
call (the admission, the dispatch, the claim) reached the replica and a later one (the result, the end of the attempt) did not.
The sentence read as if it were the whole truth, and the guide's "a call whose writes were not replicated is gone" inherited that.

## Decision

The `[SD]` sentence of the failure table now covers the call in between: it is the call as the promoted primary has it, from its
last replicated state, and a party reads that state truthfully. A handler that ran before the write of its result was replicated
may run again, because the attempt ends as the failure table says of a lost attempt (`RESPONDER_LOST`, or a redelivery of an
at-least-once op); a result a caller was told may be gone from the call. The guide says the same. The maintainer's row of the
table ("calls may vanish, dedup records may vanish, duplicate execution possible") is not changed and is the broader of the two.

## Consequences

No scenario runs the in-between case: it rests on the two that do and on how a lost attempt ends, which other scenarios
prove. A scenario that holds the replica's link cut between the claim and the result would show it, and is left to whoever
closes the duplicate-execution question of a failover.
