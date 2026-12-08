# 0136. A NOT_FOUND of a cancel by key does not say that the call has ended

- Status: Accepted. Amends [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md)
- Date: 2026-12-07

## Context

`CancelRequest` already declares a `KeySelector{op, idempotency_key}` and the core can cancel by key, but the node answers `UNIMPLEMENTED`. A cancel by key of a call no attempt claimed completes it `CANCELLED` and releases its Dedup Record ([§14.6](../spec/14-idempotency-dedup.md)), so the same cancel sent again finds no record. A caller that resends a cancel it never saw answered would read `NOT_FOUND` and take it for a call that never existed.

## Decision

`NOT_FOUND` as the answer to a cancel by key means that no call this party may cancel holds the key in its scope now: the key is unused, or held in another scope, or held by a call whose cancel rule refuses the party, and the answer does not say which. A caller must not read it as "the call has ended", and it does not say that no call existed. The answer to the first cancel by key carries the call id of the call it cancelled (`CancelResponse.status.call_id`), and a caller that must read what became of that call reads it by that id, through `GetCall` or an attach. This amends [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md), which says `NOT_FOUND` must say that no call holds the key now: the meaning is the wider one stated here, since a call whose cancel rule refuses the party holds the key too. The documentation of `KeySelector` and [§17.1](../spec/17-cancellation-detach-attach.md) say so.

## Consequences

No field is added: `CancelResponse` already carries a `CallStatus` whose `call_id` is the call id. A caller that resends a cancel by key after losing the first answer is told `NOT_FOUND`, and what it lacks is the id it never received; the SDK keeps the call id from `Accepted` and prefers it, as the spec says.
