# 0583. private_key_jwt verification is turned on by the composition root, and an assertion is federated without it

- Status: Accepted
- Date: 2026-12-16

## Context

The verifier needs what the registry does not hold: the token endpoint URL, the issuer, and for a Client with a `jwks_uri` the function that fetches the keys and the refresh policy, which the composition root builds from the configuration of `auth.user.jwks` as it does for federation.

## Decision

- `ClientAuth::with_private_key_jwt(PrivateKeyJwt)` turns the method on. `PrivateKeyJwt::new` takes the token endpoint, the issuer, the registry, a function from a `jwks_uri` to a `FetchKeySet` and the refresh policy, and pairs every `private_key_jwt` Client with its keys; `warmup_targets` names the caches to warm.
- Without it an assertion is only ever federated, as before: a Client's assertion is then refused as one from an unknown issuer. That is a failure that closes, and what a node that has not wired the method does.
- The `ostrel` binary's `node::auth::client_auth` calls it; that wiring belongs to the work package that touches the composition root, and until then the `jwks_uri` of a Client is not fetched by a running node.

## Consequences

The method is complete in the crates and refused in the binary until the composition root calls it; the row of `docs/DEFERRED.md` names it.
