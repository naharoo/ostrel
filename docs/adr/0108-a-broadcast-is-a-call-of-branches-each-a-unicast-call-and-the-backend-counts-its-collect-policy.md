# 0108. A Broadcast is a call of branches, each a unicast call, and the Backend counts its Collect Policy

- Status: Accepted. Amended by [0120](0120-a-broadcast-goes-to-every-group-with-a-live-registration-is-read-as-finished-once-decided-and-is-served.md)
- Date: 2026-12-05

## Context

[§15](../spec/15-broadcast.md) makes a Broadcast one branch per group, each behaving like a unicast call pinned to its group, and says the Backend applies the Collect Policy mechanically as a counting rule, stores a `decided_outcome` as soon as it is reached and treats the call as finished from then on. [§19.3](../spec/19-backend-abstraction.md) and [§21](../spec/21-backend-redis.md) name the branch fields, the collect counters and the early-exit cancel flags, and leave to the Backend what the call-level outcome contains, what the cache limit counts, what a deadline makes of a Broadcast that has no branch yet, and how a dispatch that cannot apply to a call is refused. [ADR 0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) expects `Moved.attempts` to name branches, and [ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md) and [ADR 0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md) settled the rules a branch now holds.

## Decision

**A unicast call is a call of one branch.** Both adapters keep one implementation of every rule of a branch (continuations, first-wins, stopping attempts, the pending outcome, group places, `avoid_session`, the time range): the memory adapter holds a Broadcast as one such engine per branch and the Redis scripts load a call as one of its branches. Only what belongs to the call as a whole is new: the state, the counting, the decision and the completion.

**Before its dispatch a Broadcast is one call.** It is admitted, waits, backs off and fails as a unicast call does (the wait of an `AT_LEAST_ONCE` Broadcast is the `Wait` entry of ADR 0102; a reaper dispatches it when members appear, and a wait that ends with no group ends `NO_RESPONDERS`, executed NO, with no branch). Its record lists no branch. `dispatch(Target::Broadcast { groups })` applies once, from `ADMITTED`, `WAITING` or the `BACKOFF` of its first attempt, and makes one `QUEUED` branch per group in the order named, each at the dispatched attempt, with an invocation in its group's queue and a `Queue` entry of its own. A second dispatch of branches is `Stale`. `dispatch(Target::Group { branch, group })` retries one branch in `BACKOFF` whose current attempt is the one dispatched; the `RetryDue` entry is of that branch (`call_id|branch`).

**What is invalid, with nothing written.** A Broadcast with no group, a group named twice, no Collect Policy, a quorum above the number of branches (a quorum of zero cannot be written), a Collect Policy with any other target, a branch retried in a group that is not its own, a unicast or unassigned target for a Broadcast call, a branch the call does not have, a Broadcast or branch target for a unicast call, and a queue expiry beyond the time range. A call that is unknown or has moved on is `Stale`. `ResolveReason::CollectSatisfied` is `Invalid`: the Backend decides a collect in the step that ends the branch that decides it and nobody else sends it.

**The counting rule.** After every end of a branch, while the call is undecided, with `ok` the branches that ended `OK`, `terminal` the branches that ended and `total` all of them: `ALL` decides when `terminal = total` (`OK` if `ok = total`, else `INCOMPLETE`); `FIRST_OK` decides `OK` at `ok ≥ 1`, else `INCOMPLETE` when `terminal = total`; `QUORUM(n)` decides `OK` at `ok ≥ n` and `INCOMPLETE` as soon as `ok + (total − terminal) < n`. When a decision is reached with branches left, the Backend cancels them in the same step: a branch with no live attempt ends `CANCELLED` with detail code `COLLECT_SATISFIED`, executed NO, at once; one with live attempts gets that outcome pending and its attempts stop for the reason `COLLECT_SATISFIED`, each told to cancel. A branch that stops this way can still win with an `OK`.

**The decided outcome.** The call-level outcome is fixed at the decision: its code, `executed` (YES if any branch YES, else UNKNOWN if any UNKNOWN, else NO), `attempts` (the sum of the branches') and the call id, with the results of the branches as they stand: each branch in the order of the dispatch with its outcome if it is terminal and else the outcome it takes when its attempts end, and the response of a winning `OK`. It never changes: a result a branch gives afterwards is recorded on the branch only. The call completes when every branch is terminal, with the decided outcome as its own; its stored result is the decided outcome with an empty payload and the branch results, so the caller of a Broadcast and a duplicate read the same set. The state of the call is `COMPLETED` if every branch is terminal, else `RUNNING` if any branch runs, else `QUEUED` if any is queued, else `BACKOFF`. A cancel of a call that is decided returns the decided outcome and changes nothing.

**A cancel and a deadline decide too.** A cancel ends every branch with no live attempt `CANCELLED`, stops the others with `CANCELLED` pending (first pending outcome wins, an attempt timeout's yields), and decides `CANCELLED`. The deadline ends the branches with no live attempt `DEADLINE_EXCEEDED` and stops the others with that outcome pending, and decides `INCOMPLETE` unless the policy decided already: **a Broadcast is never given a bare `DEADLINE_EXCEEDED`**, so a Broadcast whose deadline comes before its dispatch ends `INCOMPLETE`, executed NO, with no branch. The deadline is applied once.

**The cache limit counts the results together.** `max_cached_result_bytes` is compared with the sum of what the results of the decided snapshot count (the response of an `OK`, the encoded error of a declared error). The Dedup Record completes, `cached` if the sum fits, when the decided outcome is `OK` or `INCOMPLETE`, and is released when it is `CANCELLED`. That `INCOMPLETE` keeps the record is what [§14.6](../spec/14-idempotency-dedup.md) and [§15.6](../spec/15-broadcast.md) say, and it never lets handlers that ran run again under the same key. The call keeps its stored result for its retention either way. A result a branch gives after the decision is not counted.

**Slots and the Dedup Record are the call's.** A Broadcast holds one concurrency slot and one Dedup Record from its admission until the call is `COMPLETED`, that is, until the last branch ends, whatever its branches and its decision did before. The group places are the branches': every end of a branch's attempt gives its place back, and a branch the collect is stopping holds its place until it ends.

**What a transition reports.** `Moved.attempts` lists each attempt that moved, in every branch, each naming its branch in its `AttemptRef`; `Moved.call` is the call's own move (its derived state before and after and its outcome once `COMPLETED`); a replay reports the state the call stands in and `made: Replay`. A branch that ends with no attempt is read from `call()`. `Completion::Accepted { is_final }` says whether the result ended its branch.

**The Redis layout.** `layout.rs` stays at version 1: a unicast call is stored with none of the new fields, exactly as before, so a record the earlier scripts wrote is read as it was. A Broadcast adds `dispatch` (`BROADCAST`), `branches`, `collect`, `decided`, `dec:{branch}` and `decp:{branch}` to the call hash and `br:{branch}:payload` and `:size` to each branch.

## Consequences

The core can dispatch to the groups of its Membership snapshot, retry a branch alone and read the decided outcome, with `supported_semantics` refusing a Broadcast until M2-2 lifts it. The decision, its early exit and the completion cost one pass over the branches per branch end: linear in the number of groups, the same in both adapters. The stored result of a Broadcast keeps one outcome and one payload per branch, so a Broadcast to many groups with large responses stores them all for its retention.

A branch's own end still reads `is_final` per branch, so an observer that counts calls finished counts `Moved.call.outcome`, not `is_final`.

## Alternatives considered

The call-level outcome from the branches at completion rather than at the decision: it would let a late branch change what the caller was told, which the spec fixes.

A second implementation of the branch rules for a Broadcast: every ADR 0104 and 0107 rule would have to be kept equal in two places.

The deadline of a Broadcast with no branch as `DEADLINE_EXCEEDED`: the spec forbids a Broadcast caller a bare one.
