# 1406. A claim counts a group's running attempts only where a limit asks for them

- Status: Accepted. Amends [0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md)
- Date: 2026-12-26

## Context

[ADR 0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md) bounded the cost of a claim by the size of the group set it counts: "up to the limit, as the set never holds more". That holds only where a limit exists. The set of an op and a group holds every running attempt of the op in the group, those of calls that carry no group limit included, and a call without a limit is never refused for its size, so nothing bounds it. Both adapters nevertheless counted it at every claim: the Redis script read the call hash of every member of the set before it entered an attempt, and the in-memory Backend looked every attempt of every op of the registration up in its call at every claim. The M12 benchmark record showed the opening storm of `connections` paying that cost on every claim of an unlimited op. The limit lives on the call ([0107]), so a claim cannot know before it reads a call whether it needs the count.

## Decision

**The count is lazy.** A claim counts the attempts of an op that run in the claimer's group only when the call it is about to claim names a limit for that group, and counts them once per claim: the count is kept and raised as the claim starts attempts, and it is exact because the claim is one atomic step. A call that names no limit for the group is claimed without reading one member of the set. This holds for `claim_invocations` and for `dispatch_and_claim`, in every adapter that holds the set in a form it must read member by member (Redis, memory).

**What the count counts is unchanged.** A limited call counts every live attempt of its op in its group whose lease has not passed, those of calls without a limit included, exactly as before; the guarantee that `group_max_in_flight` is never exceeded, also under parallel claims, is untouched. Conformance tests F473 to F477 pin it on every adapter.

**An unlimited group's set stays bounded by live leases.**

- Redis: when an attempt enters the set of a claim that loaded no count, the script drops the members whose score (lease end) has passed by one `ZREMRANGEBYSCORE`, reading no call. A member whose lease holds and whose call is gone stays until its lease lapses or a limited claim counts the set; the key's native expiry is already set to the last member's score. Every path that ends an attempt still removes its member.
- Memory: the places of an op are pruned only after a limit of the claimed call asked for them, for that op and the claimer's group, and every path that ends an attempt removes its place.

**What a limited call still pays.** A call with a group limit still reads each member of its op's set for its group, those of unlimited calls too, because limits live on the call: its claim costs time proportional to the attempts of the op running in the group, however few of them carry the limit. A workload that mixes limited and unlimited calls on one op pays this on every limited claim. An O(1) count would need every path that ends an attempt to remove its member and the claim to count live leases with `ZCOUNT`; it is deferred ([the deferred issue](https://github.com/naharoo/ostrel/issues/137)) and to be built only if such a workload exists.

**The layout is unchanged.** `LAYOUT_VERSION` is 2 on `master` (0107 says it stays 1, which was true when it was written). This change alters no stored key, field or meaning: the set is the same zset with the same members and scores, and it was always allowed to hold members that fail the count's checks. The exact count of a limited claim drops them; the running count of `members` does not check calls (see Consequences). It does not raise the version.

## Consequences

The cost of a claim of an unlimited op no longer depends on how many attempts of the op run in the group: on Redis it makes the same commands with none and with sixty running (a test reads `INFO commandstats`), and in memory it checks no attempt (a test counts the checks). A limited claim keeps the cost 0107 described, now stated as above. A set of an unlimited op may hold, until their leases lapse, members the old per-claim read would have dropped sooner. The exact count of a limited claim checks every member's call, so a limit is never exceeded or loosened by them. The running count of `members` (`leased_in_group`, a `ZCOUNT` by lease with no call check) does not: a member whose call is gone, which only state loss such as a failover leaves behind, counts as running until its lease lapses. That count feeds the choice of a Responder and is never a limit, so the orphan costs at most one lease of skewed selection.

## Alternatives considered

Keeping the count at every claim and making it cheaper (a `ZCOUNT` of live leases for unlimited ops): it is exact only if every path that ends an attempt removes its member, which the set was designed not to rely on ([0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md)); that is the deferred O(1) count above.

Moving the limit to the op or the registration so that the claim knows without a read: limits are a property of the call's policy snapshot, and calls of one op admitted under different revisions carry different limits.
