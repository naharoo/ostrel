# 1505. A sharded Backend routes each operation by the slot of its call, fans it out, or asks the home shard

- Status: Accepted
- Date: 2026-12-28

## Context

A Backend of several shards must answer the whole port as one. Each operation either belongs to one call, to every shard, or to what belongs to no call. A call id carries its slot, and a slot maps to one shard.

## Decision

`ShardedBackend` sits below the port and routes as follows. Operations on one call (admit, wait, dispatch, dispatch_and_claim, complete, resolve, progress, call, call_status, result, branch_results, streams, cancel, dedup_record) go to the shard of the call's slot; a batch is split by shard and its answers reassembled in order; a selector by idempotency key uses the slot of the key's hash. register, renew, deregister, migrate, sweep and release_expired go to every shard, and a sweep shares one batch budget. Contracts, revisions, deks, audit, nodes, samplers, `now()` and the registrations listing are read on the home shard (the shard of slot 0). `members` reads the home shard and adds the running attempts of the other shards. `layout_version` answers only when all shards agree. `capabilities` is the AND of the flags and the least `max_value_bytes`. `cluster_counts` sums calls in flight and queue depth, takes the most registrations and the fewest free credits; it is not atomic across shards. A deletion of a contract is refused as in use when any shard holds a live call of its ops. A Backend of one shard passes every operation straight through without wrapping any id.

## Consequences

One shard behaves as the plain adapter. Counts read across shards can disagree for a moment. A contract deletion scans calls of the ops on every shard.
