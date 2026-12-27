# 0107. Group concurrency is a set of running attempts, counted at the claim

- Status: Accepted. Amended by [1406](1406-a-claim-counts-a-groups-running-attempts-only-where-a-limit-asks-for-them.md), [1420](1420-the-postgres-members-read-counts-leased-attempts-and-a-call-that-is-gone-counts-until-its-lease-lapses.md)
- Date: 2026-12-05

## Context

[§26.4](../spec/26-quotas-capacity.md) bounds the attempts of an op that run in one group (`group_max_in_flight`) and says the Backend enforces it at claim time over a per-(op, group) set of running attempts that every transition ending an attempt takes the attempt out of, with expired members pruned lazily. [§11.5](../spec/11-call-lifecycle.md) puts an `ANY` or `PREFERRED` `AT_LEAST_ONCE` call that waits in the op's unassigned queue, which any group's registrations may claim from. Both adapters refused the two until now. The spec leaves some cells to the Backend: where the limit is read, what counts as a member while an attempt stops or its lease has passed, how an invocation of the unassigned queue is counted, and what the Backend does with a limit it cannot enforce.

## Decision

**The limit.** The Backend reads it from the claimed call's own policy snapshot, for the group that claims: the group's entry of `per_group`, else `default_limit`, else none. Calls of one op admitted under different revisions can carry different limits, so each invocation is judged by its own call's. A limit of zero would let no attempt run and a name in `per_group` that is no group name could never match: both are `Invalid` at `admit`, before anything is written, in both adapters (`GroupLimits` in the port parses them once).

**The set.** The group in-flight set of an op and a group holds the attempts of the op that run in the group. An attempt enters it in the claim's own step, and a claim never passes the limit: rounds of one invocation per op run until `max`, each attempt entering before the next round asks for room, and the check and the entry are one atomic step in each adapter (the memory adapter's lock, a script). It leaves in the step that ends the attempt, at every place ADR 0104 names: a winning or non-winning result, a retry, a redelivery, an attempt timeout or a missed progress report that stops and then ends, a lost lease, a stop grace, a superseded attempt. A member counts only while its attempt is live and its lease has not passed, and its call is not missing, terminal or expired. The count checks this every time and drops the members that fail, so an entry a failover or a missed removal left behind never counts and no sweep is needed: there is **no `SweepKind` for the set**. A heartbeat moves the member's score (Redis) as it moves the lease. A lease that has passed is not renewed (`GONE`), so an attempt that dropped out of the count cannot return to it.

**A stopping attempt keeps its place until it ends.** [§13.5](../spec/13-retries-redelivery.md) holds the dedup record and the quota slots until the last live attempt ends, and a stopping attempt may still win and is still running its handler: the group's limit protects the downstream the handler uses, so it holds the place too.

**The unassigned queue.** An invocation dispatched with `Target::Unassigned` waits in the op's unassigned queue. A claim by a registration reads the registration's group queue of each op and the op's unassigned queue, takes the older of the two heads it may claim (a head it may not claim is skipped: avoided, expired, not allowed to the group by `allowed_groups`, or without room under the limit), and runs the attempt in the claimer's group, whose limit applies and in whose set it counts. Redelivery of an attempt queues in that group. The queue expiry, the deletion with the call and `avoid_session` are those of a group queue. `allowed_groups` of `Some` and empty allows no group: nothing claims it, it expires.

**One home for the time range.** `check_time_range` in the port holds the rule `MAX_BACKEND_TIME_MICROS` states; `Next::check_range`, a deadline at `admit`, the end of a wait and a `dispatch`'s `queue_expires_at` use it, and an adapter that holds times as doubles asks it instead of keeping a copy. A time beyond it is `Invalid` before anything is written.

**The Redis layout.** `layout.rs` stays at version 1: only keys and fields were added. `ginflight:{op}:{group}` is new; the call hash gains `group_limits` (JSON of `d` and `g`, absent for a call whose groups are not limited, which is exactly what the earlier scripts meant, as they refused any limit); an `inv` hash gains `allowed_groups` (absent: any group, as before). The `q:{op}:*` queue is new. An attempt claimed by the earlier scripts is in no set: while it runs it is not counted. That is not a hole, as the earlier scripts admitted no call with a limit, and the attempt is gone with its own life.

**An answer sent again.** A claim sent again by its `claim_id` returns the invocations it first gave and enters nothing; a set holds an attempt once whatever sends it, and an attempt that ends twice leaves once (`resolve` and `dispatch` sent again are `Stale`, `complete` replays), so a lost answer never makes a limit count a place twice or free it twice.

## Consequences

The core can pass the group limits it already writes into the snapshot and dispatch to the unassigned queue; deciding which group, when to wait and `OVERLOADED` stay M2-2's. The ends of a Broadcast's branches join the set's removals in the Broadcast stage: a branch's attempt is an attempt of its group.

A claim does work in proportion to the places of the groups it reads: up to the limit, as the set never holds more, and the invocations it skips under a full group. Memory counts by looking each member up in its calls; Redis reads each member's call hash.

A heartbeat that arrives after its lease passed finds the attempt `GONE` while the handler may still run: the count then holds one place less than the handlers running. This is the cost of a lease that bounds what the Backend believes, and the bound the spec chose by pruning on the score.

## Alternatives considered

Counting live attempts by scanning every call (memory) or keeping a counter (Redis): a scan is linear in all calls, and a counter drifts when an answer is lost or a node dies, which the set pruned against its calls cannot.

Holding the place of a stopping attempt only until it stops: it would let a group run past its limit while a handler that was told to stop still runs against the shared downstream.

Counting an unassigned invocation against no group until a registration is chosen: the claim is the choice, and it is the only point where the limit can be enforced exactly.
