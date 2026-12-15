# 0498. A refused credential is counted once, where it is decided, under a surface and a reason from closed sets

- Status: Accepted
- Date: 2026-12-15

## Context

[§28.3](../spec/28-observability.md) names `ostrel_auth_failures_total` with the labels `surface`, `reason` and `node`, and says a label is a bounded technical name. A token, a client id or a peer address in a label would make the series unbounded and would leak the credential.

## Decision

- **Surfaces** are `grpc` and `http` (the Listener kind, for calls, Sessions, and the user token of a call), `token` (the token endpoint) and `control` (the control port).
- **Reasons** are `missing` (no credential where one is required), `malformed` (not text, no bearer scheme, an empty token, a token that does not parse, a request that names its client in more than one way), `expired`, `invalid` (does not verify, or names a client that may not authenticate), `unknown_issuer` (a user or control token of an issuer no issuer entry trusts) and `not_accepted` (a user token on a Listener with `accept_user_auth: false`). Each is chosen by an exhaustive match on the refusal the surface decided, in one module of `ostrel-core`; a new refusal kind does not compile until it is mapped.
- A refusal is counted once, at the place that decides it: the Listener's authentication for a client token and a user token, the two checks an edge makes before the core is asked, the Session's authentication and renewal, the token endpoint's refusal of a client, and the control port's refusal of a token.
- **Not counted**: a valid token that grants the control port no role, and a call refused for a permission, which are refusals of authorization and already end a call with its own outcome; a token request refused for its grant type, scope, form or a rate limit, which concern no credential; a Session that the node refuses for its `Hello`.
- A node with no refusal exposes no series, as the other counters do.

## Consequences

An alert on `reason="expired"` finds a client that does not renew; `reason="invalid"` from `token` finds a client guessing a secret. A refusal that carries a message the caller is not told reaches the metric only as its reason.
