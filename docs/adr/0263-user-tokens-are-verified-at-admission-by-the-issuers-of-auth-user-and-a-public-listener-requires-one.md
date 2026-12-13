# 0263. User tokens are verified at admission by the issuers of `auth.user`, and a public listener requires one

- Status: Accepted. Amends [0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md) (the sentence that the data plane rejects every user token). Amended by [0266](0266-the-gateway-judges-a-caller-with-no-client-token-when-it-reads-the-call-header-and-a-session-always-needs-a-client-token.md): a caller with no client token is judged when its header is read. Amended by [0265](0265-a-client-token-identifies-its-client-on-a-listener-that-requires-no-client-auth-and-only-the-admission-of-a-call-needs-a-user-token.md): the requirement of a user token is that of admitting a call, not of re-attaching to one
- Date: 2026-12-13

## Context

[§25.3](../spec/25-auth.md) defines user auth: issuers selected by `iss`, JWT validation as for every surface, attribute mappings over `claims`, `required_attributes`. The machinery exists since M3 as `TokenIssuers` (`ostrel-auth`), which control auth already uses; the data plane did not call it. The spec leaves some points open for the data plane.

## Decision

1. **One verifier.** The data plane verifies a user token with `TokenIssuers`, the type control auth uses; there is no second verifier. A node without an `auth.user` section trusts no issuer, so every user token on it is `REJECTED/UNAUTHENTICATED` (unknown issuer).
2. **Every refusal is `REJECTED/UNAUTHENTICATED`, executed `NO`, with nothing written to the Backend**: an expired token, one not yet valid, a malformed one, one from an unknown issuer, one whose signature does not verify, one whose keys cannot be fetched, one missing a required attribute. The detail never names which check failed [SD]: it says "the user token is not valid", so the detail a caller reads reveals nothing of the issuer configuration; the time a refusal takes may, because an unknown `iss` is refused before any key lookup (see the row *The timing of a user token's refusal tells which issuers a node trusts* of `DEFERRED.md`). The reason reaches the node's log, with the issuer the token names where the node trusts it and never the token or a part of it, not the caller. `USER_AUTH_NOT_ACCEPTED` ([0260](0260-a-listener-that-accepts-no-user-auth-refuses-a-user-token-before-verifying-it.md)) is the only detail code of these refusals.
3. **A listener with `require_client_auth: false` requires a user token** [SD], as [§24](../spec/24-edge-http.md) says for HTTP and the stub did: a call with neither a client token nor a user token is `REJECTED/UNAUTHENTICATED`. A client token that is presented on such a listener is still verified, and the call is then a call of that client and that user. [0201](0201-a-client-auth-listener-without-an-auth-client-section-is-a-structural-violation.md)'s and [0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md)'s account of the listener as a deliberate hole is unchanged: the user token is the only credential there.
4. **The tenant is resolved from the real attributes**: `tenancy.tenant` is evaluated with the caller's `client` and the verified `user`, in the order of its expression (the default prefers `user.tenant` over the client's `tenant` label, [§25.5](../spec/25-auth.md)). The result becomes `Caller.tenant`.
5. **The key sets of the user issuers are warmed and then refreshed every `jwks.refresh_interval`** by the background task that already warms control issuers and federation entries, on the node's injected clock. While that task runs, an admission is served the keys held whatever their age and waits on no fetch for it; a `kid` the cache does not hold still fetches, within `min_refetch_interval`.
6. **A client token is checked before a user token** and verification is async: a key-set fetch is awaited at admission. Admission is async already, so no new thread or task is needed.

## Consequences

- Where the key set of an issuer cannot be fetched and none is cached, calls with its tokens are refused; the issuer's other tokens and every call without a user token are unaffected.
- A caller that sends a bad user token on a listener where the user token is optional (an internal listener) is refused, not downgraded to "no user": a token that is presented is always judged.
- `Caller.user` carries the normalized attributes; making them reach the call record, the `Invocation`, the dedup scope, quotas and logs is later work.
