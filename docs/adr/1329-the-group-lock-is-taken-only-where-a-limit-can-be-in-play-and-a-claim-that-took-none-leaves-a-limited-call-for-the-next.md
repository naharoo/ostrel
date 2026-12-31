# 1329. The group lock is taken only where a limit can be in play, and a claim that took none leaves a limited call for the next

- Status: Accepted, then rolled back before release: the group lock is taken for every claim and step again (see Consequences). It amended [1316](1316-locks-are-taken-in-one-written-order-and-a-claim-never-waits-for-a-call-row.md) and [1420](1420-the-postgres-members-read-counts-leased-attempts-and-a-call-that-is-gone-counts-until-its-lease-lapses.md)
- Date: 2026-12-30

## Context

A claim and a step of `dispatch_and_claim` took the group advisory lock of every op they serve whether or not any call carried a group limit. Claimers of one group and op serialised for the length of their transaction although an op without limits has nothing to count. [1420](1420-the-postgres-members-read-counts-leased-attempts-and-a-call-that-is-gone-counts-until-its-lease-lapses.md) kept the lock unconditional because taking it only when a limited call is met would put the call row before the group lock, a lock taken against the written order of [1316](1316-locks-are-taken-in-one-written-order-and-a-claim-never-waits-for-a-call-row.md), and could let a limit be exceeded under parallel claims.

## Decision

- **The lock is decided before the first lock, from a fact that cannot change under the claim.** A claim reads the ops of its registration and asks, by the partial index `calls_limited_by_op`, whether any call of those ops that has not ended carries a group limit. If one does, the claim takes the group locks at the place it always took them, so the order of 1316 is untouched. A step takes the lock only when its own call carries a limit for its group, which it knows once it holds the call row, the place it always took the lock.
- **A claim that took no group lock never takes a limited call.** A limited call that arrives after the probe is passed over like a call its group has no room for and stays queued; the next claim sees it in the probe and takes the lock. The lock is never taken later in the claim, because by then the claim holds invocation rows another claimer that holds the lock may wait for, which is the cycle the order forbids.
- **The limit stays exact.** A limit is checked only when a limited call is claimed, and every claim of a limited call holds the group lock, so two of them never count at once. A claim of an unlimited call that runs without the lock beside a limited claim is ordered after it, as a claim that began later would be: the limit bounds the attempts a limited call may start beside, and an unlimited call starts regardless.
- The ops the probe read can differ from the locked registration's if it was registered again between the two reads; the claim then takes the lock.

## Consequences

An op without a group limit no longer serialises its claimers on the group lock. A claim that passes a limited call that arrived in the gap between its probe and its read is not woken for it: the poll fallback delivers it, one poll interval later, on a race the length of one statement. A deployment that gives every call a limit pays the probe beside the lock it paid before.

**Measured and rolled back.** On the rig, with eight claimers and no group limit, the claim without the lock was 21.5 % (64 in flight) and 29.7 % (256) slower than the claim with it, the ranges apart, and restoring the lock made it 22.8 % and 12.4 % faster; the rollback itself measured 35.8 % and 26.5 % faster than the change at 64 and 256 in flight. The likely cause, not profiled: claimers that hold the lock claim in turn, and without it the losers of `FOR UPDATE SKIP LOCKED` rescan the head the winner took. The maintainer ruled the probe not an optimization: the unconditional lock of 1420 is back, the probe and the partial index `calls_limited_by_op` are removed (layout 4 was unreleased, so no bump), and 1316 and 1420 stand as they were. The evidence is `docs/benchmarks/deferrals-measures.md`.

## Alternatives considered

- Taking the lock when the first limited call is met: rejected, it is the order inversion of 1420.
- A counter row of limited calls for each op: rejected, it makes each limited admission and completion write one more hot row.
