# 0426. A Backend failure of its own on a write is unconfirmed

- Status: Accepted. Amends [0402](0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md)
- Date: 2026-12-15

## Context

[ADR 0402](0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md) recorded a write
`unconfirmed` when the Backend said `Ambiguous`, and `denied` for `Internal`, `Conflict` and `Invalid`. A Redis
write does not roll back what a Lua script wrote before it hit a runtime error, and an `Internal` raised by an
adapter that could not decode a reply comes after the script ran. So an `Internal` on a write may follow an
applied write, which is exactly the case 0402 keeps from being `denied`.

## Decision

- A `BackendError::Internal` on a write is reported and recorded as the `Ambiguous` one: a 503
  `urn:ostrel:control:unconfirmed`, audit outcome `unconfirmed`, and a bulk that meets it is partial with the
  cancels confirmed so far.
- `Conflict` and `Invalid` stay `denied`: the adapter refused them before it wrote.
- The cause of an `Internal` is still logged by the node and never sent.

## Consequences

- No write that may have been applied is recorded `denied`.
- An operator whose write failed for an adapter fault is told to check before repeating it.
