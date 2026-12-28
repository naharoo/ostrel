# 1512. A claim sent again is answered by the shard that holds its entries

- Status: Accepted
- Date: 2026-12-28

## Context

A claim visits shards in rotation. Sent again after a shard recovered, it could start entries on a second shard.

## Decision

Before claiming afresh the router asks the shards, in the order of the claim id, for a prior answer (`replay_claim`, `replay_expired`). A shard answers a replay without writing. A claim id therefore never holds entries on two shards, and the replay answers what the first send answered, even though a skipped shard has work now.

## Consequences

One extra read per shard on a first claim; a replay needs only the shards that hold its entries.
