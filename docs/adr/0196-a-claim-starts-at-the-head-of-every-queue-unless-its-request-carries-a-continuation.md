# 0196. A claim starts at the head of every queue unless its request carries a continuation

- Status: Accepted
- Date: 2026-12-09

## Context

The first design of the bound kept, per registration and queue, the place its next claim went on from. Review found it wrong: with capacity 1 and a backlog that kept arriving, entries behind the cursor that had become takeable were overtaken by newer ones for as long as the queue never emptied; after the head's slot was freed the next claim began at the cursor, reached the end with nothing and left the head to the poll interval; Redis kept the cursor across a registration redefined, the core's fake across a deregistration. Nothing of it can be right without being stored, expired and kept in step across adapters and the fake.

## Decision

The Backend stores no cursor. A claim starts at the head of each queue unless its request carries a continuation ([ADR 0194](0194-a-claim-that-stopped-at-the-bound-hands-out-a-continuation-and-the-backend-keeps-no-cursor.md)); the node's loop passes it in the next claim of that loop only ([ADR 0195](0195-the-node-claims-again-at-once-while-the-answer-says-it-stopped-at-the-bound.md)). Every new wake, every claim after credits return and every poll starts at the head: oldest first as before the bound, and a slot freed at the head is taken by the next claim. Within one chain no entry is read twice.

## Consequences

The total work of a wake is not reduced: N passed-over entries are still read, in N/256 scripts, by every registration that is woken, and each chained claim writes a replay record. That cost is a row of `DEFERRED.md`: the chained queue wake removes the factor of the registrations, and the measurement is the last work package's. Breaking changes that simplify are wanted while Ostrel has no deployed node, so the first design is deleted, not kept beside this one.
