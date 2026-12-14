# 0318. The call answers name the wait they applied and the deprecation of the op

- Status: Accepted
- Date: 2026-12-14

## Context

The spec lists `Deprecation` and `Preference-Applied` among the response headers and says `Prefer: respond-async`
answers `202` with a body `{"callId": "...", "state": "QUEUED"}`. It does not say what `Preference-Applied`
carries for a wait, which value `Deprecation` has, what a `202` that was not asked for carries, or what a
protobuf caller of any of them is sent.

## Decision

1. **`Preference-Applied` carries what was applied.** `respond-async` where the call was answered `202` at once,
   and `wait=<seconds>` of the wait *after the cap of sixty seconds*, not what the caller asked for: a caller
   that asked for `wait=600` is told `wait=60`. It is set whenever the read applied the wait preference, even
   when the call needed no waiting because it had ended, and is absent when no preference was given. A `202`
   the node chose because `max_sync_wait` passed carries none.
2. **`Deprecation: true`** is set on every answer whose op is deprecated: from the admission on an accepted
   call, whatever its outcome and whether it is answered `200`, `202` or a problem; from the revision the
   call ran under on a call resource, in either form ([ADR 0317](0317-a-result-the-node-cannot-tell-is-internal-and-never-a-result-left-out.md)).
3. **A `202` names the call and where to read it**: `Location: /v1/calls/{id}` and `Ostrel-Call-Id`. The body
   of `respond-async` is the spec's, with `"state": "QUEUED"`. The body of a `202` after `max_sync_wait` is the
   same without `state`, since the node did not read the call's state and a wrong state is worse than none.
   A protobuf caller is sent the `CallStatus` with the same fields.
4. **A synchronous answer waits for `min(attachment deadline, max_sync_wait)`**: the attachment ends at the
   call's own deadline by itself, so the node waits `max_sync_wait` at most, and an answer that is ready wins
   over the end of that wait.
5. **A caller that asks for an event stream is refused `406 ACCEPT_UNSUPPORTED` by the call answers** until the
   server-sent events of the listener take that form over.

## Consequences

- A caller tells what the node did from the headers alone, and a client library can retry the read with the
  wait it was granted.
- The `202` of an unasked-for wait has no `state`, so a client reads the call to learn it.
