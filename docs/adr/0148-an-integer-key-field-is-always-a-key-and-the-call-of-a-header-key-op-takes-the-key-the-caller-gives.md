# 0148. An integer key field is always a key, and the call of a header-key op takes the key the caller gives

- Status: Accepted
- Date: 2026-12-07

## Context

A stub refused an integer key field of `0` as empty, which the idempotency rules accept, and `Call` had no way to carry a header key.

## Decision

A key field the request always holds (an integer without explicit presence, not behind a message) is never checked. An absent optional integer, an absent message on the path, and an empty string or bytes stay empty and are refused before anything is sent. `Call::idempotency_key` sets the header key, and the generated call of an op whose key is the header has `idempotency_key(String)`; an op whose key is a request field has none, as the node ignores a key beside its field.

## Consequences

- Generating a key for a header-key op and reusing it on resubmission is not done here; it is left to the caller SDK's behaviour work.
