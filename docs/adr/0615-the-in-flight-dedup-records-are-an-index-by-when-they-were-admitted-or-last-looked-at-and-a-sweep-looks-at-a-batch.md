# 0615. The IN_FLIGHT Dedup Records are an index by when they were admitted or last looked at, and a sweep looks at a batch

- Status: Accepted
- Date: 2026-12-17

## Context

An `IN_FLIGHT` Dedup Record names the call that owns it and does not expire by time. When the record of that call is lost, as in a Redis failover, the record reads as absent wherever it is read and the next claim of its key replaces it, but nothing ever deleted it: `sweep(Dedup)` deleted only expired `COMPLETED` records and stored answers, so the record of a lost call whose key nobody claimed again stayed, one small hash each. The spec says the sweeper checks these too.

## Decision

- **The index.** The Redis Backend keeps a sorted set `dedup:inflight` of the names of the `IN_FLIGHT` records, scored by the Backend time they were admitted. It is an additive key, as the indexes of [0467] and [0494] were, and `LAYOUT_VERSION` does not move. `admit` adds the record it claims (a replaced record keeps one member, with the new score), and settling a record removes it, whatever the effect.
- **The walk.** `sweep(Dedup, batch)` looks at no more than `batch` of them, oldest first, besides the expired records and answers it deletes as before. A record whose call record is gone is deleted and counted. A record whose call lives is kept and **moved to the back of the index** (its score becomes the time of the look), so that a run of live records older than a gone one never hides it from the sweeps that follow. A member whose record is no longer `IN_FLIGHT` is dropped from the index. Everything is one script, so a record claimed again between the read and the delete is the new call's and is kept.
- **The memory Backend** walks its records, deletes the `IN_FLIGHT` records whose call record is gone up to the batch, and now reads such a record as absent, as Redis does and the spec says; a gone call is a state a test makes through `BackendFactory::lose_call`.
- Conformance first: F408 (gone records deleted up to the batch, and read as absent before any sweep), F409 (a record whose call lives is never deleted, however many come before a gone one), F410 (a record a later call claimed after its call was lost is kept).

## Consequences

The index costs one `ZADD` on each admission of a keyed call and one `ZREM` when it ends. A sweep costs at most `batch` extra looks. A gone record behind more live ones than the batch is deleted by a later sweep, not by the first: the port says so, and the conformance tests assert the sum of the sweeps that look at every record. The score of an index entry is the last look and no longer `admitted_at` after a rotation; the record's own `admitted_at` is untouched.
