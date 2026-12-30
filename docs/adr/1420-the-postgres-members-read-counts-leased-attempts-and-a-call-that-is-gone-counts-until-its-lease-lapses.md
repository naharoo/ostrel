# 1420. The Postgres members read counts leased attempts, and an attempt whose call is gone counts until its lease lapses

- Status: Accepted. Amends [0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md) for the read of `members`. Amended by [1329](1329-the-group-lock-is-taken-only-where-a-limit-can-be-in-play-and-a-claim-that-took-none-leaves-a-limited-call-for-the-next.md)
- Date: 2026-12-27

## Context

`members_of`, which every dispatch calls, reported the running attempts of each group with the function a claim uses to enforce a limit: it counts the attempts of the op in the group whose lease has not passed and whose call has not ended, by joining each attempt to its call. That count is exact and a limit needs it. The read of `members` is only a hint to the choice of a Responder, and the join read one call row for every running attempt of every group on every dispatch ([1406](1406-a-claim-counts-a-groups-running-attempts-only-where-a-limit-asks-for-them.md) made the same point for the claim).

## Decision

**`members` counts the attempts of the op in the group that hold a lease**, from the attempts alone, without reading their calls. An attempt whose call is gone (state loss such as a failover leaves it) counts as running until its lease lapses, and so does one whose call completed but whose attempt row is not yet ended. This is the count the Redis adapter's `members` already gives: its in-flight entry of an attempt is scored by the end of the lease and is removed in the two places an attempt ends (when a call completes and when another attempt supersedes it), never by the loss of the call, which is what conformance test F493 pins on every adapter. The memory adapter counted an attempt only while its call was there; it now keeps the lease of an attempt whose call was lost and counts it until the lease lapses. The count a limit enforces is unchanged: a claim of a limited call still joins the calls, and `group_max_in_flight` is exact.

**The group advisory lock stays unconditional.** The claim takes it whether or not a call carries a limit. Taking it only when a limited call is met changes the order of the locks (the call row comes before the group) and risks a limit being exceeded under parallel claims; it is deferred with the measured cost.

## Consequences

An orphaned attempt skews the choice of a Responder for at most one lease. The cost of a `members` read no longer grows with the running attempts of the op through the calls table.

## Alternatives considered

Keeping the exact count for `members`: it reads a call row per running attempt, for a number that only orders candidates.
