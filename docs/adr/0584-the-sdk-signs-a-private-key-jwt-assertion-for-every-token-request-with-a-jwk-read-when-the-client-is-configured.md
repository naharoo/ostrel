# 0584. The SDK signs a private_key_jwt assertion for every token request with a JWK read when the client is configured

- Status: Accepted
- Date: 2026-12-16

## Context

A Client registered with `private_key_jwt` must sign its own assertions ([§25.2.2](../spec/25-auth.md)); the SDK's configuration named a private key file and a key id ([§30.2](../spec/30-sdks-codegen.md)) but could authenticate with neither. The plan asks for a credential of its own: a private JWK from a variable or a file, an assertion per token request, a lifetime of 60 seconds, a random `jti`, `aud` the token endpoint.

## Decision

- The key is a JWK (Ed25519 as `OKP`, ES256 as `EC` with `P-256`, RS256 as `RSA` with its CRT members) in the variable `OSTREL_PRIVATE_KEY` or in the file named by `OSTREL_PRIVATE_KEY_FILE`. The variable is new: the spec named the file only. Both set is refused, none is refused, and a key that is unreadable or no usable JWK is refused with a typed `ConfigError` when the client is configured, not at the first token request. A key given in code wins over the environment, as every setting does.
- `OSTREL_KEY_ID` names the key in the `kid` of the assertions instead of the `kid` of the JWK; with neither, the header has no `kid`.
- Every grant signs a new assertion: `iss` = `sub` = the client id, `aud` the token endpoint URL the client posts to (told to `ClientTokens` by `with_token_endpoint`; without it the grant fails with `NoAudience` and posts nothing), `exp` sixty seconds after the client's own clock reading, a `jti` that is a fresh random UUID. The grant also sends `client_id`, which the node accepts when it equals `iss`.
- The signature never leaves the process and never fails open: a source of randomness that cannot be had yields an empty signature, which the token endpoint refuses.
- A key is never printed: its `Debug` is redacted and the errors name the member that is wrong, never its value.

## Consequences

The SDKs of M8 copy this shape: one variable, one file, one key id, an assertion per grant. A rotated key is picked up by a restart: unlike a federation assertion, the key is read once. A key whose algorithm the node refuses is refused at the token endpoint as `invalid_client`, as any signature it cannot verify.

The refusal of a new assertion by a full `jti` cache is not counted by `ostrel_auth_failures_total`: that counter's reasons are the closed set of refused credentials, a full cache is a limit of the node, and a throttled token request is not counted either. The row of `docs/DEFERRED.md` says what is left.
