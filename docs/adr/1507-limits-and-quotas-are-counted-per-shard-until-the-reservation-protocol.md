# 1507. Limits and quotas are counted per shard until the reservation protocol

- Status: Accepted. Amended by [1577](1577-a-test-of-the-catalogue-sets-the-clock-of-the-shard-that-holds-its-call-and-the-node-keeps-the-clock-of-the-home-shard-until-m15.md)
- Date: 2026-12-28

## Context

Group limits and exact quotas span calls of many slots; the reservation on a designated shard is a later stage.

## Decision

Until then the sharded memory vehicle makes every sample call in one slot, so one shard counts them, and the catalogue tests of calls with an idempotency key under a limit, whose key puts them in another slot, were named in a list of tests the factory did not run. The list left with the reservation protocol, and no such list exists.

## Consequences

Every catalogue test runs against four shards.
