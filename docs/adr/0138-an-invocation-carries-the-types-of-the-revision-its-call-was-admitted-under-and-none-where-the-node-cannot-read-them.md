# 0138. An invocation carries the types of the revision its call was admitted under, and none where the node cannot read them

- Status: Accepted. Amends [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md)
- Date: 2026-12-07

## Context

`Invocation.request_type` and `Invocation.response_type` are on the wire and the node set neither: what a claim returns is the call's record, which holds the op and the revision the call was admitted under but not the names of the contract's messages. A responder's handler context needs them, and a call keeps the revision it was admitted under, so the names are those of that revision and not of the newest.

## Decision

The names come from the registry the node already holds, never from the claim. `ResponderSessions::invocation_types(op, revision)` resolves the revision a call was admitted under, and no other: the latest revision costs no Backend read, and an older revision is read from the Backend once and kept. A revision the node cannot read, because the Backend no longer has it or what it has does not load, is never replaced by another revision's: its invocation carries empty names, because a wrong name is worse than none and a call keeps its admitted revision. The Session asks for the types once per claimed invocation, through a use case bound in the composition root.

The node keeps what it learned of a revision, including that it cannot read it, in the cache of the revisions older than the latest, which holds 256 revisions and forgets the one it remembered longest when a new one arrives; a contract's entries go when the contract is deleted or the node replaces everything it held. A revision therefore costs at most one Backend read while it is remembered, however many invocations name it. A read that failed (the Backend could not be reached) is not remembered: that invocation carries empty names and the next one reads again. What `LatestRevisions::revision_for_call` answers, which validates a result against the revision of its call, is unchanged: it still falls back to the latest revision of the contract, which is compatible within the major version, and it shares the cache.

Where the node cannot name the types, the invocation is sent with both empty: a contract the node does not hold, an op the revision does not have, an INVALID op, a revision it cannot read, and an older revision whose read failed (the failure is logged). The attempt is claimed already and its lease runs, so refusing the delivery would lose it to `RESPONDER_LOST` for want of a name; a responder that needs the names reads empty strings as "not told".

## Consequences

An older revision's first invocation costs one Backend read, and every invocation after it none, whether the revision was read or found unreadable. A responder that reads empty names cannot tell a revision the node lost from an op it does not know, and never reads another revision's names.
