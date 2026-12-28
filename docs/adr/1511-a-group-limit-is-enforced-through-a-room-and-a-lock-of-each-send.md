# 1511. A group limit is enforced through a room and a lock of each send

- Status: Accepted
- Date: 2026-12-28

## Context

A group's limit is counted across shards while claims run on each of them in parallel.

## Decision

A send takes a group lock whose holder is a fresh token of that send, never the claim id, so a resend neither re-takes nor frees a lock whose first step is still in flight. The lock names a room: the places the claim may take. A room is valid for half the reservation lease on the clock of the claiming shard, and an expired room names nothing. A lock is released after every outcome but one of unknown result (success and a definite rejection alike); an ambiguous or internal failure leaves it to lapse. When the rooms the shard accepts run out after the bounded attempts, the claim is answered as dispatched and not claimed (`GroupAtLimit`) and its credits are refunded. The validity assumes shard clocks run at the same rate; their offsets do not matter.

## Consequences

A group limit is never passed by a lock that outlives its step; a claim under heavy contention may be dispatched and left to the next claim.
