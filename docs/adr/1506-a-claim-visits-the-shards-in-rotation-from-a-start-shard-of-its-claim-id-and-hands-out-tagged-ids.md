# 1506. A claim visits the shards in rotation from a start shard of its claim id and hands out tagged ids

- Status: Accepted
- Date: 2026-12-28

## Context

Claims of invocations and of expiries must reach every shard without one shard starving the rest, and a claim sent again must find the same entries.

## Decision

The start shard is the first eight bytes of the sha256 of the claim id, big-endian, modulo the shard count. `claim_invocations` visits the shards in rotation from it and answers at the first shard with invocations or a continuation, OR-ing `passed_over`; its continuation is tagged `<shard>:<inner>`. `claim_expired` visits in the same order, tags each expiry id with its shard, and `ack_expired` untags and groups by shard. The `calls` listing merges the pages of the shards by call id and hands out the call id of the last item as its cursor, since any shard resumes after a call id. Subscriptions: a call channel on the call's shard, contracts and membership on the home shard, queue and node on every shard with the events merged.

## Consequences

A claim sent again finds the same shard. The ids of a claim are opaque to callers, so the tags change nothing outward.
