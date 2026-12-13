# 0298. A unary gRPC refusal carries its detail code in an `ostrel-detail-code` trailing-metadata key

- Status: Accepted
- Date: 2026-12-13

## Context

`Cancel` and `GetCall` refuse a caller with a status code and the message of the refusal alone, so `USER_AUTH_NOT_ACCEPTED` and the other coded refusals of [§12](../spec/12-outcomes.md) reach their caller only as text. `Invoke` and `Attach` carry the code in their `Final` frame. This is the question [ADR 0260](0260-a-listener-that-accepts-no-user-auth-refuses-a-user-token-before-verifying-it.md) left open. A `google.rpc.Status` detail would need the `tonic-types` dependency.

## Decision

A status that refuses a unary RPC (`Cancel`, `GetCall`) for a `Rejection` with a detail code carries the metadata key `ostrel-detail-code`, which tonic sends as trailing metadata. Its value is `Rejection::detail_code`, the function the `detail_code` of a `Final` frame is read from, so the two paths cannot drift. A rejection with no detail code adds no key.

## Consequences

A caller of a unary RPC tells the refusals apart without reading text, and the gRPC edge and the HTTP edge tell a caller the same code. A reader of the status that ignores metadata is unaffected. A status with no `Rejection` behind it (a malformed id, an internal error) carries no key.
