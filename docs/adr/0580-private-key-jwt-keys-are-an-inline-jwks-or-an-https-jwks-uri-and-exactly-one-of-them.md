# 0580. A private_key_jwt Client has its public keys as an inline JWKS or an https jwks_uri, and exactly one of them

- Status: Accepted. Amends [0043](0043-config-yaml-parsing-and-schema-interpretation.md), [0051](0051-client-auth-tokens-and-keys.md) and [0063](0063-oauth-routes-on-data-listeners.md)
- Date: 2026-12-16

## Context

The spec says a `private_key_jwt` assertion is verified against the Client's registered public JWKS (inline) or its `jwks_uri` (fetched and cached), and is silent on a Client that names both or neither, on the scheme of a `jwks_uri`, and on an inline document that holds no usable key. [0043](0043-config-yaml-parsing-and-schema-interpretation.md) made an inline `jwks` an unknown key and [0051](0051-client-auth-tokens-and-keys.md) refused the load of a `private_key_jwt` Client until the method was supported; [0063](0063-oauth-routes-on-data-listeners.md) lists the method in the token endpoint metadata although no such Client could be loaded.

## Decision

- `methods.private_key_jwt` holds exactly one of `jwks` (a JWKS document) and `jwks_uri`. Both, neither and any other key are refused when the config is read (`invalid value: map, expected exactly one of `jwks` or `jwks_uri``).
- The registry parses an inline document when it loads and refuses one that is not a key set (`JwksInvalid`) and one with no key Ostrel can verify with (`JwksEmpty`), since a Client that can never authenticate is a mistake to report at startup.
- A `jwks_uri` must be an https URL with a host (`JwksUriNotHttps`), and it is only ever the URL the registry holds: an assertion names no URL.
- `PrivateKeyJwtNotSupported` is gone; the listing of Clients shows the method as `private_key_jwt`, by name alone, never a key.
- The metadata's `private_key_jwt` is true for a node whose composition root turns the method on ([0583](0583-private-key-jwt-verification-is-turned-on-by-the-composition-root-and-an-assertion-is-federated-without-it.md)).

## Consequences

A bad key set fails at startup, not at the first assertion. A deployment that wants a key set it cannot ship inline uses `jwks_uri`; a deployment on a network that serves keys over plain http cannot, by design.
