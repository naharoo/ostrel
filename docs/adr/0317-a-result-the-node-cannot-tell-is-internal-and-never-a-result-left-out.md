# 0317. A result the node cannot tell is `INTERNAL`, and never a result left out

- Status: Accepted; amended by [0325](0325-a-status-of-a-call-needs-its-revision-only-where-it-tells-a-result-or-a-declared-error.md)
- Date: 2026-12-14

## Context

A call's result and its declared error are bytes of messages of the revision the call ran under, and an HTTP
caller reads them as JSON, so the node has to tell them in that revision and never in the latest, which may no
longer have a field the call was made under. `CallRevisions` reads the revision from the call's own record and
answers `RevisionUnread::Unreadable` for one the node does not hold, cannot load, or whose op is not valid in
it. The edge holds no revision ([ADR 0302](0302-a-json-request-is-transcoded-inside-the-admission-against-the-revision-it-resolves.md)),
so it is handed something that tells.

A caller that is answered `200` with no result reads "the call produced nothing". When the truth is "this node
cannot read the contract the call ran under", that is a lie about whether a result exists.

## Decision

1. **The edge is handed a function, `ReadTelling`, that answers a `CallTelling`**: whether the op is deprecated
   in the revision, and how a result and a declared error are told as JSON. `TellingOf::Call(call_id)` is the
   revision of the call's record, which every read of a call resource asks for; `TellingOf::Op { op, revision }`
   is the revision of an admitted call, a joined call included, which the answer to an accepted call asks for.
   The latest revision is never asked for. The edge never holds the revision itself.
2. **A telling that cannot be had is `500 INTERNAL`**, on every path that would have told something: an accepted
   call whose result or declared error is told, a call resource that names an op, a cancel. The problem keeps
   what the call did (`executed`, `attempts`, the call id) and says no more than that the result cannot be
   told; the node logs the reason and the revision. The same holds for bytes that are not the message, and for
   an error type the revision does not declare.
3. **A telling is read only where something is told or a deprecation is carried.** A protobuf caller of an
   accepted call is answered the response bytes untold and needs none; a status that names no op (the standing
   of a call a party may cancel but not attach to, and `RESULT_EXPIRED`) needs none.
4. A call that is unknown, not exposed on the listener or not visible to the party is `404` with the one detail
   `unknown call`, whichever of the three it was, as on gRPC.

## Consequences

- No answer lacks a result that exists; a node that cannot read a contract says so, to every caller of every
  call under it, until the revision is readable again.
- A status read of a call still going on is `500` too when its revision is unreadable: the node cannot say
  whether the op is deprecated, and the result it will later have cannot be told either.
- The composition root binds `ReadTelling` to `CallRevisions` over the Backend and the registry; it is
  tested end to end in the acceptance scenarios.

## Alternatives considered

- **`200` with the result left out.** Rejected: indistinguishable from a call that produced none.
- **Telling with the latest revision when the call's own is unreadable.** Rejected: it silently drops what the
  call was made under.
