# 0672. The URL a listener serves the token endpoint at is an audience of a client assertion, beside the endpoint and the issuer

- Status: Accepted. Amends [0581](0581-a-private-key-jwt-assertion-is-checked-with-no-clock-skew-an-expiry-of-at-most-five-minutes-a-subject-equal-to-its-issuer-and-a-jti.md)
- Date: 2026-12-17

## Context

An assertion's `aud` must be the token endpoint URL or the issuer ([§25](../spec/25-auth.md)), compared exactly with `auth.client.token_endpoint` (by default the issuer and `/oauth2/token`) or `auth.client.issuer`. An SDK signs for the URL it posts to, `OSTREL_ENDPOINT` and `/oauth2/token`, and a node whose issuer is not the URL its clients reach it at refuses every such assertion unless `OSTREL_TOKEN_ENDPOINT` is also set. RFC 8414 reads the token endpoint as the URL the metadata names, which is the node's own.

## Decision

- A `private_key_jwt` assertion also names a valid audience when it holds the URL the listener that took the request serves the token endpoint at: the scheme (`https` where the listener has TLS, else `http`), its bind host and port, and `/oauth2/token`, compared exactly. The control port gives its bind address and `http`.
- The URL comes from the configuration of the listener, never from the `Host` header or `X-Forwarded-*`: the sender of a request chooses those, and an assertion a relying party received for its own URL could otherwise be presented here under a `Host` that names that URL. The binding of an assertion to this endpoint is therefore not weakened.
- A listener bound to a wildcard address (`0.0.0.0`) has no URL a client addresses it by, so for it this adds no accepted audience in practice; the configured `token_endpoint` and `issuer` are what such a deployment sets, as before. Federated assertions are checked against the `audience` of their entry and are not affected.

## Consequences

A client that addresses a node by the bind address of its listener needs no `token_endpoint`. A deployment behind a proxy or a name keeps setting `auth.client.token_endpoint` (or the SDK's `OSTREL_TOKEN_ENDPOINT`) to the URL its clients sign for.
