# 1560. A claim claims on the shard of its id and visits the others only when they may hold an invocation

- Status: Accepted. Amends [1506](1506-a-claim-visits-the-shards-in-rotation-from-a-start-shard-of-its-claim-id-and-hands-out-tagged-ids.md)
- Date: 2026-12-29

## Context

A claim of invocations visited the shards in rotation, and on each it reserved credits when the shard did not keep them, claimed, and settled the credits: three steps a shard, one after another. An empty claim, which a Responder waiting for work sends again and again, cost `3 × shards` steps. The measurement of the research round (`benchmarks/deferrals-research.md`) put a lone call at 2.5 ms on one shard, 6.4 ms on two and 7.8 ms on four, with 11.6, 25.3 and 37.7 scripts a call.

The guarantees of [1510](1510-credits-are-kept-on-one-shard-and-taken-before-a-claim-starts.md) (a registration never exceeds its credits) and [1512](1512-a-claim-sent-again-is-answered-by-the-shard-that-holds-its-entries.md) (a claim id never holds entries on two shards) are not to weaken.

## Decision

- `ShardableBackend` gains `may_claim(request)`: whether a claim of the request may find an invocation on this shard, read and nothing written. `false` is a proof, given only when the shard holds the registration of the Session and nothing waits in a queue the registration reads, claimable by it or not, so that a claim that passes an invocation over still says so. Its default answers `true`, so an adapter without the question visits the shards in turn as before.
- The router claims on the shard the claim id names, always, and so the claim record, the replay and the refusal of a claim id used for another claim stay where they were. When that answers nothing, the router asks all the other shards together whether they may, and visits in turn, with the credits reserved and settled as before, only those that say they may and those that cannot be asked. A shard that is down is therefore visited and skipped by `proves_not_executed` as before, and affects its own slots only.
- A claim that finds entries on a shard keeps them there, and the anchor of the claim id is settled to that shard, so a claim id still holds entries on one shard at most. Credits are reserved only for a shard that is visited, so a registration still never takes more than it advertises.
- An invocation queued on a shard after its probe is the race a claim passing a shard already ran: its enqueue publishes a notification and the Responder claims again.
- The steps one after another of an empty claim are the anchor, the claim on the shard of its id with the credits it reserves and settles, the others asked together, and the settling of the anchor: six at most whatever the shard count, and nine when the entries are on another shard. A test of the router counts them on a rig that tapes each step of its shards.
- The probe is implemented for the memory and Redis adapters (one read-only script on Redis). The Postgres adapter keeps the default, which is deferred.
- The anchor, the credits and the claim are not folded into one script: the credit keeper is another shard than the one the claim runs on in `(shards - 1) / shards` of the claims, and one script cannot write to two shards.

## Consequences

The cost of an empty claim stops growing with the shards, and one shard is as before: the claim on the only shard, no probe. A claim that finds entries on a far shard costs the probe and the visit, a step more than before when only one shard was asked, and fewer when many were. An adapter that answers `true` for everything is correct and as slow as before.

## Alternatives considered

- Claiming on every shard at once: gives one claim id entries on several shards, which 1512 forbids.
- Folding anchor and credits into the claim: see above.
