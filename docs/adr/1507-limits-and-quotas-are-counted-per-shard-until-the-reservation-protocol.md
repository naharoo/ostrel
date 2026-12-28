# 1507. Limits and quotas are counted per shard until the reservation protocol

- Status: Accepted
- Date: 2026-12-28

## Context

Group limits and exact quotas span calls of many slots; the reservation on a designated shard is a later stage.

## Decision

Until then the sharded memory vehicle makes every sample call in one slot, so one shard counts them, and the catalogue tests of calls with an idempotency key under a limit, whose key puts them in another slot, are named in the factory's `deferred` list and counted as run. The list leaves with the reservation.

## Consequences

Eight catalogue tests do not run against four shards yet; the deferral names them.
