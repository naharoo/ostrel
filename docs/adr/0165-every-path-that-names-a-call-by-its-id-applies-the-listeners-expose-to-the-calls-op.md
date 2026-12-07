# 0165. Every path that names a call by its id applies the listener's expose to the call's op

- Status: Accepted
- Date: 2026-12-07

## Context

[§11](../spec/11-call-lifecycle.md) applies a listener's `expose` to admission, and a cancel by key applies it to the op it names ([ADR 0142](0142-a-cancel-by-key-is-served-to-a-caller-that-lists-cancel_by_key-and-its-refusals-are-the-statuses-of-a-cancel-by-call-id.md)). A cancel by call id, `GetCall` and `Attach` applied only the op's own `authz` rules to the call the id names, so a party that held the id of a call of an op its listener hides could read, attach to and cancel that call through that listener. The maintainer decided that they must apply `expose` too.

## Decision

- Every path that names a call by its id on a data listener applies the listener's `expose` to the call's op: a standalone `Cancel` by call id (and the status read after it), `GetCall`, `Attach` and a re-attach. The rule is the one that hides an op from an `Invoke` and from a cancel by key: `ensure_visible_on`, which the three paths reach through the node's call authorization (`ensure_seen_on`).
- A call whose op the listener does not show is answered exactly as a call that does not exist: `GetCall` and a cancel `NOT_FOUND` with the detail `unknown call`, an `Attach` the `Final` of `REJECTED/NOT_FOUND` with the same detail; nothing else is revealed, no transition is made, and for a cancel no cancel is sent to the Backend. The exposure check comes before the op's `authz` rules, so a party the rules would allow, the Client that made the call included, is refused as a stranger is.
- Visibility is the only part of `Invoke`'s resolution that applies. A call whose op became INVALID stays readable, attachable and cancellable on a listener that exposes it. An op exposed only through a label no listener can serve stays hidden, as on `Invoke`.
- An in-stream `Cancel` or `Detach` on an `Invoke` or `Attach` stream is not checked again: the stream was opened through the listener's check.
- A call whose op the node no longer knows at all (its contract deleted) keeps today's answer, the one of a call that does not exist, because the node holds no policy to apply a rule of.

## Consequences

A party cannot learn that a call id is real, nor act on its call, through a listener that hides its op. A contract change that hides an op from a listener makes its running calls unreachable through that listener, though not through another that exposes it; a party that must keep reaching them uses such a listener. End to end this is tracked by the milestone row for a harness listener that hides an op.
