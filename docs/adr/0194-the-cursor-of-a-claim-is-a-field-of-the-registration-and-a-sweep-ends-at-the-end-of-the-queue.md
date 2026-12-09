# 0194. The cursor of a claim is state of the registration, and a sweep ends at the end of the queue

- Status: Accepted
- Date: 2026-12-09

## Context

A bound needs a place to go on from, and it must not starve what is behind it ([ADR 0193](0193-a-claim-passes-over-at-most-256-entries-of-each-queue-and-says-when-it-stopped.md)).

## Decision

**Owner and end.** The cursor belongs to one registration and one queue: Redis keeps it in the field `claim_cursors` of the registration's hash (per queue key the `[score, member]` of the last entry passed over or taken), memory in the registration's lease entry. It ends with the registration: deregistration and the sweep delete the hash or entry. Registering again may keep it (Redis) or lose it (memory); a lost cursor costs only a rescan from the head, which no test of the port may depend on.

**Rule.** A claim reads a queue forward from its cursor, or from the head without one. Reaching the end of the queue ends the sweep: the cursor is cleared and the next claim begins at the head, so an invocation that became takeable behind the cursor (its group emptied, the avoided Session left) is reached by the next sweep, and a claim that read a whole queue without stopping behaves as before. A claim that stopped at the bound keeps the last entry it passed over. A claim that began at a cursor and ended by filling its `max` keeps the last entry it passed over or took, so it does not spend the bound on the same prefix again; one that began at the head and filled its `max` keeps none. A queue the claim did not read keeps its cursor. There is no wrap inside a claim, so a sweep is at most a queue's length divided by the bound claims long, and the node does not claim again once a sweep has ended.

**Redis.** A cursor whose member left the queue is placed by its score and then its member among the entries of that score, compared byte by byte, since entries enqueued in one microsecond share a score.

## Consequences

No new key and no TTL of its own, and no layout version (a node of the previous layout ignores the field). A cursor written by one node is read by any other, since claims of a registration run on its Session's node but may follow it.
