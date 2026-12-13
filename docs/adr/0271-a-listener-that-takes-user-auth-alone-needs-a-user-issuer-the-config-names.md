# 0271. A listener that takes user auth alone needs a user issuer the config names

- Status: Accepted. Amended by [0274](0274-a-dev-node-validates-its-config-as-one-that-reads-user-tokens-unverified.md): a dev node is not asked for a user issuer. Amends [0261](0261-a-listener-that-takes-no-client-auth-and-no-user-auth-is-a-structural-violation.md)
- Date: 2026-12-13

## Context

[0261](0261-a-listener-that-takes-no-client-auth-and-no-user-auth-is-a-structural-violation.md) refuses the listener that could authenticate nobody because both flags are off. A second shape has the same effect: `require_client_auth: false` and `accept_user_auth: true` where the config has no `auth.user` issuer. A node with no user issuer trusts none ([0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md)), so every user token on that listener is refused and, with no client token required, no call on it can ever authenticate. The node would start and serve nothing, as in 0261, and [0201](0201-a-client-auth-listener-without-an-auth-client-section-is-a-structural-violation.md) is the rule of the client side (`auth.client`) with no counterpart on the user side.

## Decision

`ClusterConfig::validate` reports, for every listener with `require_client_auth: false` and `accept_user_auth: true` where `auth.user` is absent or names no issuer, a violation at `listeners[N].accept_user_auth` of kind `NeedsSection` for `auth.user`, in listener order beside the other violations of the listeners. A listener with both flags off keeps the single `NothingCouldAuthenticate` violation of 0261 and gets no second one. A listener that requires client auth is not asked for a user issuer: a user token there is optional.

## Consequences

- Every config with a listener that takes user auth alone names at least one user issuer; `config check` and the node's startup agree, as they do for 0261 and 0201.
- A dev node keeps the listeners of its settings file and replaces `auth.user` with none, so the rule would have refused a file that started before it; [0274](0274-a-dev-node-validates-its-config-as-one-that-reads-user-tokens-unverified.md) says a dev node reads user tokens unverified and is not asked for an issuer.
- The message says the config "does not have" the section, which is slightly off for a section that is present with an empty `issuers` list; the key says where to look, and the case is rare.
