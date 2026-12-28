# 1513. A write fanned out to every shard asks every shard and answers the first refusal after the last

- Status: Accepted
- Date: 2026-12-28

## Context

Register, renew, deregister and migrate go to every shard. Stopping at the first refusal left the shards after it unasked and the cluster half-made.

## Decision

The router asks every shard in order, collects the answers and answers the first error once the last was asked. Sent again, the write makes the shards whole, as each operation is idempotent per shard. A renewal merges its answers: `Gone` if any shard lost the registration, otherwise the earliest expiry.

## Consequences

A refusal is still an error to the caller, but no shard is left unasked.
