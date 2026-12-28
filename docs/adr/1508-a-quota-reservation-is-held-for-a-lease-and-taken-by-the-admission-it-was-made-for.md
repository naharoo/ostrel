# 1508. A quota reservation is held for a lease and taken by the admission it was made for

- Status: Accepted
- Date: 2026-12-28

## Context

A quota is enforced on one shard, the call is stored on another, so no single step can both count the quota and store the call. Between the two a node may die.

## Decision

The router reserves each quota on its enforcing shard under a request id, admits the call on its own shard, then confirms. A reservation nobody confirms lapses after `RESERVATION_LEASE` (30 seconds, the clock of the enforcing shard) and its place is taken back by the quota sweep and counted in `ostrel_quota_reservations_reclaimed_total`. A resent admission with the same call id takes the reservation made for it and takes no second place. A confirmation that finds its reservation lapsed is fenced: it is refused and the admission is not stored. Each resend of a lost answer uses a fresh request id; the price is that a reservation whose answer was lost holds a place until its lease lapses.

## Consequences

A quota is never over-spent by a dead node, at the price of a place held for up to the lease. The lease is read on the enforcing shard's clock alone.
