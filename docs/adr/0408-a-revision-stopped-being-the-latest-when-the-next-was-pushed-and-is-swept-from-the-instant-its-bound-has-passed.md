# 0408. A revision stopped being the latest when the next was pushed, and is swept from the instant its bound has passed

- Status: Accepted
- Date: 2026-12-15

## Context

[§9.3](../spec/09-registry.md) says a revision older than the retained count is deleted "never before" the summed bound has passed "since they stopped being the latest", on the Backend's clock. It does not say how the Backend knows when a revision stopped being the latest, nor whether the instant the bound is reached is "before" or "after" it.

## Decision

- A revision stopped being the latest at the push time of the revision that replaced it, the next revision number of the same contract, as the Backend stamped it.
- A revision is deleted when `now >= replaced_at + bound`; one microsecond earlier it is kept. This is how every expiry and the `Audit` sweep read a bound: at or after.
- The replacing revision is always newer than the revision it replaces, and a sweep deletes oldest first, so the replacing revision is still stored when the older one is judged.
- The stored layout does not change and the layout version is not bumped: the memory Backend keeps every revision's push time, and the Redis `rev:<n>:meta` JSON already holds `pushed_at`.

## Consequences

- No new field is written by a push, so no stored data needs a migration.
- A contract deleted and pushed again keeps its numbers (a deletion keeps the last revision number), so a replacing revision is never confused with an older one.
- A revision whose replacing revision is itself absent is not swept; that cannot arise, since a sweep deletes the older first and only a contract deletion removes the rest together.
