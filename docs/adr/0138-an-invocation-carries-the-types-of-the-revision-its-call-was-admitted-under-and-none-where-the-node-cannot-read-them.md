# 0138. An invocation carries the types of the revision its call was admitted under, and none where the node cannot read them

- Status: Accepted. Amends [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md)
- Date: 2026-12-07

## Context

`Invocation.request_type` and `Invocation.response_type` are on the wire and the node set neither: what a claim returns is the call's record, which holds the op and the revision the call was admitted under but not the names of the contract's messages. A responder's handler context needs them, and a call keeps the revision it was admitted under, so the names are those of that revision and not of the newest.

## Decision

The names come from the registry the node already holds, never from the claim. `ResponderSessions::invocation_types(op, revision)` resolves the revision as a call's result is validated against it: the latest revision costs no Backend read, an older revision is read from the Backend once and kept, and a revision the Backend no longer has is served by the latest of its contract, which is compatible within the major version. The Session asks for it once per claimed invocation, through a use case bound in the composition root.

Where the node cannot name the types, the invocation is sent with both empty: a contract the node does not hold, an op the revision does not have, an INVALID op, and an older revision whose read failed (the failure is logged and not remembered, so the next invocation reads again). The attempt is claimed already and its lease runs, so refusing the delivery would lose it to `RESPONDER_LOST` for want of a name; a responder that needs the names reads empty strings as "not told".

## Consequences

An older revision's first invocation costs one Backend read, and every invocation after it none. A responder cannot tell a revision the Backend lost from the latest's names: both are compatible by the rule that serves them.
