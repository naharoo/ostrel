# 0562. The envelope has a ninth purpose, `user_attributes`, for the attributes a call keeps for its spans

- Status: Accepted
- Date: 2026-12-16

## Context

The associated data of an envelope names a purpose so that a ciphertext cannot be read as another kind of payload ([§27.2](../spec/27-payload-encryption.md)). The spec lists eight purposes. A call also keeps, in the clear, the attributes of its user that `observability.trace_user_attributes` names, for the spans a node exports ([ADR 0473](0473-the-attributes-of-a-calls-user-that-the-spans-show-are-stored-on-the-call-at-admission-and-payload-encryption-must-cover-them.md)); payload encryption must cover them, and none of the eight purposes names them. Reusing `metadata` would let a ciphertext of custom metadata be moved into the field of user attributes and read there.

## Decision

The purpose list of §27.2 gains a ninth purpose, `user_attributes`: `purpose ∈ {request, result, app_error, item_up, item_down, metadata, forward, token, user_attributes}`. The maintainer approved this change of the spec text. The associated data is otherwise exactly as §27.2 prints it. `ostrel-crypto` names the nine purposes in `Purpose`, and `Purpose::name` is the text written into the associated data.

## Consequences

The field that keeps a call's user attributes is sealed under its own purpose, so no ciphertext of another field opens there. Envelopes sealed before this purpose existed do not exist: nothing seals a payload yet.
