# 0676. An invocation that prefers instance labels is kept from the registrations without them for a wait, and then taken by any

- Status: Accepted. Amends [0211](0211-a-registration-declares-its-own-labels-in-its-register.md)
- Date: 2026-12-17

## Context

A registration declares instance labels ([ADR 0211](0211-a-registration-declares-its-own-labels-in-its-register.md)) that nothing read. M7c builds selection by one, for routing to the zone of a caller. The constraints: the Backend never evaluates policy, so the requirement must arrive as plain data; the memory and Redis adapters must agree; a call with no requirement must claim as before; and a requirement must never strand a call that a cluster without labels would have served.

## Decision

- **Prefer, then fall back; never require.** `DispatchSpec` gains `prefer: Option<InstancePreference { labels: BTreeMap<String, String>, wait: Duration }>`. A claim by a registration that lacks any preferred label, or has it with another value, passes the invocation over while it is younger than `wait` in Backend time (counted from its enqueue, as `avoid_session`'s second is) and takes it afterwards; a registration that carries every label takes it at once, whatever else it carries. A hard requirement was rejected: a zone with no responders left would hold a call to its deadline where the cluster without labels served it, which the constraint forbids, and no spec sentence asks for a requirement. The cost is that a call whose preferred registrations are all gone waits one wait (default 2 s) longer.
- **Where it applies.** To the queue of the group the call was dispatched to, and to the unassigned queue; registrations of other groups never compete for a group's queue, so the preference orders the registrations of one group, which is where zones live. A Broadcast and a branch of one take none: `Invalid`, written nothing, on both adapters, so that a node cannot send a preference the claim of a branch would then ignore.
- **`passed_over`.** A claim that skipped an invocation for the preference says so, as for `avoid_session`, so that the node's wake of the next registration goes on; the registration that was skipped claims again at its next claim tick, which is how the fallback is taken without a timer of its own.
- **Both adapters.** Memory keeps the preference on the queued entry and matches in the claim; Redis stores two fields on the invocation (a flat JSON list of names and values, and the wait in microseconds) and reads the claimer's labels from its registration, in the claim script. A dispatch without a preference adds two arguments (an empty list and 0) to the dispatch script and stores nothing, so a call without one claims as before. F417 to F420 pin both: the wait and its microsecond boundary, every label by name and value, the unassigned queue and a claim that takes one and skips another, and the Broadcast.

## Consequences

The matching logic was mutated on both adapters (the match inverted, all to any, the value ignored, the boundary < to <=, the deferral dropped, the skip not reported, only the first label read, a Broadcast or a branch allowed): each is killed by F417 to F420, and by the zone scenario on Redis through two nodes for the two that change what a real claim does. A preference never changes which group serves a call.

## Amendment (2026-12-17)

The queue expiry of a dispatch that carries a preference is counted from the end of its wait: `now + wait + claim_grace`, not `now + claim_grace`. A wait longer than the claim grace would otherwise let the invocation leave its queue (reselected, or `OVERLOADED`) before a registration that does not match was allowed to take it, which stranded the call the preference promises never to strand.
