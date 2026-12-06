# 0120. A Broadcast goes to every group with a live registration, is read as finished once decided, and is served

- Status: Accepted. Amends [0108](0108-a-broadcast-is-a-call-of-branches-each-a-unicast-call-and-the-backend-counts-its-collect-policy.md). Amended by [0119](0119-an-advertised-zero-of-credits-queues-an-attempt-for-the-claim-grace-and-selection-weighs-a-groups-room.md) in a Broadcast's queue expiry
- Date: 2026-12-06

## Context

[§15](../spec/15-broadcast.md) says a Broadcast takes, at dispatch, the groups with at least one live registration, one branch each, and that each branch behaves like a unicast call pinned to its group. [ADR 0108](0108-a-broadcast-is-a-call-of-branches-each-a-unicast-call-and-the-backend-counts-its-collect-policy.md) put the counting of the collect policy and the decided outcome in the Backend. The core refused `BROADCAST` dispatch by name and could neither dispatch a Broadcast nor read one for a party waiting on it. The spec is silent on a few points the core had to choose.

## Decision

**Which groups.** A Broadcast goes to every group with at least one live registration, in the order `members` gives, ignoring a group's room and credits: a branch of a group with no free credit queues like any other invocation. The snapshot is taken once, at dispatch; a group that registers later is not added.

**One queue expiry per dispatch.** Every branch of a Broadcast gets the same `queue_expires_at`: the later of the end of the wait and a claim grace from now, shortened to stay a headroom before the deadline where a group it goes to advertises no credits ([0119](0119-an-advertised-zero-of-credits-queues-an-attempt-for-the-claim-grace-and-selection-weighs-a-groups-room.md)), so a branch that no responder claims ends `OVERLOADED` or `NO_RESPONDERS` on its own, as a unicast call does.

**No group.** A Broadcast with no group, with or after a wait, ends its attempt `NO_RESPONDERS`, executed `NO`, with no branch, and the retry rule of the call's policy applies to that outcome as to every pre-claim outcome of a call: a retry backs the Broadcast off as one call, with its own attempt and retries, which its record shows as its one Unicast branch until it is dispatched. The retry takes the membership snapshot again, never waits again, and the retry budget and the headroom before the deadline end it `NO_RESPONDERS`. A Broadcast dispatched with any group has branches, which retry each alone. The wait of a Broadcast is the Backend's.

**One rule per branch.** A branch is dispatched, retried, redelivered and failed by the rules a unicast call follows. A retry goes through the `Branch` resolve target and `retry_due` decides on the state of the branch it names; a result, a lease end, an attempt timeout and a pre-claim end act on the branch their attempt names, never on another.

**What a caller reads.** A Broadcast whose outcome is decided is finished for whoever asks, though its branches still stop: a lookup reports it `COMPLETED` with the decided outcome and the decided branches, and a party waiting on it is answered at once. `Final` and `GetCall` carry the branches as the decided snapshot holds them, in the order of the dispatch, and no payload of their own; `GetCall` without the result carries no branch. A terminal Broadcast delivers the branches its stored result keeps. The `BranchResult` frames a caller receives as each branch ends are a wire change that belongs to the protocol stage.

**Served.** `supported_semantics` no longer refuses `BROADCAST` dispatch. `UnsupportedFeature::Broadcast` of the port, `CallRecordError::Unsupported`, `CallRefused::NotYetSupported`, `ResultRefused::NotYetSupported` and `NotDispatchable::Unsupported` are removed: nothing builds them.

The unclaimed invocation of a branch is classified at its queue expiry against that branch's group; a pinned call is classified against its group and a call that prefers groups against the groups it lists, as those are the only groups that could have claimed the invocation. A call that may go to any group is still classified against every group of its op, because its record does not keep the group its invocation waits in; [DEFERRED](../DEFERRED.md) names the field the record needs.

## Consequences

- A Broadcast runs end to end on the memory Backend and on Redis: each collect policy, its early exits, a branch that retries alone, the decision at the deadline, a cancel, a duplicate that attaches.
- The generator still refuses a Broadcast op, since the caller runtime cannot make one; the end-to-end scenarios call the example Broadcast ops with raw frames.
- A decided Broadcast is read as `COMPLETED` before every branch is terminal; a caller that needs the end of the last branch reads the record, as for a unicast call that stops.

## Alternatives considered

- Selecting only groups with free credits: a Broadcast would silently skip a busy group, which the spec's one branch per group with a live registration does not allow.
- Reporting a decided Broadcast as `RUNNING` until its branches end: contradicts the spec's `CallStatus.state = COMPLETED` for a decided outcome.
