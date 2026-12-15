# 0491. The sampler lease is one key the Backend grants to one node at a time

- Status: Accepted
- Date: 2026-12-15

## Context

The four gauges of [§28.3](../spec/28-observability.md) that are facts of the cluster (`ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations`, `ostrel_responder_free_credits`) would be a multiple of the truth if every node exposed them and a sum over nodes were taken. One node at a time must sample them from the Backend.

## Decision

The port gains `acquire_sampler(node, ttl) -> SamplerLease` and `release_sampler(node)`, with one lease for the whole Backend. `SamplerLease` is `Held` or `HeldBy(other)`.

- `acquire_sampler` is atomic. The lease is granted when it is free or its end has come by Backend time, renewed by its holder (to now plus the `ttl` named, which may be longer or shorter than the last), and never taken from a holder whose lease is live; a live lease of another node is answered `HeldBy(holder)`. The lease is free at the instant its end has been reached, as a node lease is absent then.
- `release_sampler` frees the lease only for its holder, so that the next request takes it at once; for any other node, and for a free lease, it changes nothing.
- A `ttl` the Backend cannot represent is `Invalid` and writes nothing, as for `node_heartbeat`.
- Conformance F388 to F393: granted when free and never taken from a live holder, the holder's renewal and a longer ttl, the instant of expiry on both sides, release by holder and non-holder, twenty nodes racing for one holder, unrepresentable ttls.
- The memory adapter keeps the holder and its end under its one lock. The Redis adapter keeps one hash `sampler` (`node`, `expires_at`) with a native expiry, read and written by one script.

## Consequences

The layout version stays 2: `sampler` is a key an older node never reads. A node that does not know the method simply never samples, which leaves its series absent, never doubled. The lease costs one small script per node per sampling interval.
