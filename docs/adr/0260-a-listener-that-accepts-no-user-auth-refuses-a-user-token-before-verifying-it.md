# 0260. A listener that accepts no user auth refuses a user token before verifying it

- Status: Accepted
- Date: 2026-12-13

## Context

[§7](../spec/07-configuration.md) gives a listener `accept_user_auth` (default true) and says nothing of what a listener with it off does with a call that carries a user token. [§11.1](../spec/11-call-lifecycle.md) step 2 authenticates a user token "if present", and until this release the data plane refused every user token as unsupported. With users built, a listener that does not accept user auth needs a stated answer: the operator who turned it off decided that no identity but the client's is read on that listener, for example because the listener faces a network where a user token is never legitimate.

## Decision

A call on a listener with `accept_user_auth: false` that carries a user token ends `REJECTED/UNAUTHENTICATED` with `detail_code` `USER_AUTH_NOT_ACCEPTED`, `executed: NO`, and nothing written to the Backend. The refusal comes **before the token is verified**: it does not depend on the token's signature, expiry or issuer, and the token is not parsed. A valid user token and a garbage one are refused alike, so a caller cannot learn from the answer whether its token would have been good.

The order of admission step 1 and 2 is unchanged: the client token is authenticated first, so a call with a bad client token is told `ClientTokenInvalid`/`ClientTokenMissing`, never `USER_AUTH_NOT_ACCEPTED`. The refusal sits between the two steps.

A call with no user token is unaffected by the flag. The detail code is the first code of the data plane that names an authentication refusal; it is listed with the others in [§12](../spec/12-outcomes.md). It is a machine-readable field of the `Final` frame that ends an `Invoke` or an `Attach`. The status of a unary RPC (`GetCall`, `Cancel`) carries the refusal as `UNAUTHENTICATED` and its message text only: the gateway's `rejection_status` has no field for a detail code, and adding one is a change of the wire contract of those RPCs that waits for the maintainer ([`DEFERRED.md`](../DEFERRED.md)).

## Consequences

- The refusal is a property of the listener and the presence of a token, so it costs no key-set fetch and cannot be used to probe an issuer.
- A listener with `require_client_auth: false` must accept user auth, or nothing could authenticate on it: [0261](0261-a-listener-that-takes-no-client-auth-and-no-user-auth-is-a-structural-violation.md).
- The edge hands admission the listener's configuration, which already carries the flag; no new input crosses the edge.
