# 0051. Client auth: tokens, keys and federation

- Status: Accepted. Amended by [0580](0580-private-key-jwt-keys-are-an-inline-jwks-or-an-https-jwks-uri-and-exactly-one-of-them.md).
- Date: 2026-12-03

## Context

Client auth (spec [§25.1](../spec/25-auth.md), [§25.2](../spec/25-auth.md)) makes Ostrel the OAuth 2.0 authorization server for Clients: it authenticates a Client by a `client_secret` (argon2id PHC hash) or by a federated client assertion (RFC 7523) from a trusted external issuer, issues RFC 9068 access tokens signed with the active signing key, and validates them on every data-plane request against the signing keys and the client registry. `private_key_jwt` is deferred to M5. The `keygen` and `secret hash` subcommands ([§5](../spec/05-binary-subcommands.md)) need the key-generation and hashing logic.

The spec leaves several points open or marked `[SD]`, and `ostrel-auth` may not depend on `ostrel-backend`, so the `Clock` port is out of reach. The crate dependency rules allow `reqwest` in `ostrel-auth` for JWKS fetching. `deny.toml` admits permissive licences only and denies known advisories.

## Decision

**Time.** Every operation that depends on the time takes `now: SystemTime` from its caller. Nothing in `ostrel-auth` reads the system clock.

**Libraries.**

- `ring` 0.17.14 (Apache-2.0 AND ISC) verifies every JWS (RS256/384/512, PS256/384/512, ES256, ES384, EdDSA), signs access tokens (EdDSA, ES256) and generates signing keys. Ostrel parses compact JWS itself, so the checks that prevent algorithm confusion are in its own code. `jsonwebtoken` was not used: its crypto backends are `aws-lc-rs`, whose `aws-lc-sys` licence includes OpenSSL terms that `deny.toml` does not allow, or RustCrypto, which brings the `rsa` crate.
- `argon2` 0.6.0 (MIT OR Apache-2.0) hashes and verifies client secrets.
- `base64` 0.23.1 (MIT OR Apache-2.0) handles unpadded base64url.
- `reqwest` 0.12.28 (MIT OR Apache-2.0) with only `rustls-tls-native-roots` fetches federation JWKS: rustls with the ring provider, and the operating system's roots through `rustls-native-certs`. reqwest 0.13 cannot be used: every one of its rustls features brings `rustls-platform-verifier`, which depends on `webpki-root-certs` (CDLA-Permissive-2.0, which `deny.toml` does not allow). 0.12 still receives releases.
- `rustls` 0.23.47 (Apache-2.0 OR ISC OR MIT), already in the tree through reqwest, is used without a crypto provider, only to parse and check a `jwks_ca_file` bundle. A bad CA file is then reported as an invalid CA certificate, not as an opaque client-builder error.
- `glob` 0.3.4 (MIT OR Apache-2.0) expands `auth.client.clients_files`.
- `tokio` with only its `fs` feature reads the bearer token file without blocking the runtime.

**JWT verification (every issuer).**

- `alg: none` in any letter case and every `HS*` algorithm are refused before any key is looked at. Other unknown names are refused as unsupported. `crit` headers are refused: Ostrel understands no extensions.
- The key is selected by `kid`. Without a `kid`, the token is accepted only if exactly one key of the set can verify its algorithm.
- A key verifies only the algorithms of its type: RSA keys verify RS* and PS*, P-256 keys ES256, P-384 keys ES384 and Ed25519 keys EdDSA. A JWK that declares an `alg` verifies only that algorithm. RSA moduli shorter than 2048 bits are rejected by ring.
- A fetched JWKS keeps only the keys Ostrel can verify with. Other key types and curves, keys whose `use` is not `sig`, and keys declaring a refused algorithm are skipped. A malformed key of a supported type fails the whole document.
- `iss` must match exactly. `aud` (a string or an array of strings) must contain the configured audience. `exp` is required. `nbf` and `iat` are checked when present. With skew `s`, a token is expired once `now ≥ exp + s`; it is refused when `nbf > now + s` or `iat > now + s`. NumericDates may be fractional and must be non-negative.

**Access tokens.**

- Header `{alg, kid, typ: "at+jwt"}`. `alg` is EdDSA or ES256, taken from the active key's type.
- Claims: `iss`, `sub` = `client_id`, `client_id`, `aud`, and `iat` = `nbf` = the current second, rounded down. They also carry `exp` = `iat` + `token_ttl`, `jti` (128 random bits, base64url) and `ostrel_labels`.
- `token_ttl` must be a whole number of seconds greater than zero; anything else is rejected, not rounded.
- Validation accepts `typ` `at+jwt` or `application/at+jwt` in any letter case. It requires `sub` equal to `client_id`, then requires the Client to be registered and enabled now. It returns the Client with its current registry labels.
- `auth.client` has no `clock_skew`. Ostrel's own tokens are validated with 30 s, the default skew of every other issuer [SD].

**Signing keys document.** It has exactly the shape `{"keys": [{"kid", "status", "jwk"}]}`; unknown members are refused. `status` is `active` or `verify_only`, and exactly one key is `active`. Every key must be Ed25519 or P-256, the only types Ostrel signs with. The entry's `kid` replaces any `kid` inside the JWK. The active key's `d` must form a key pair with its public key. Error messages report document positions, never key material. The published JWKS holds every key's public members with `use: "sig"` and its `alg`.

**Key generation.** The kid of a generated key is the RFC 7638 thumbprint of its public key: unique, and derived from the key. The caller chooses the status. Payload keys (`--kind payload`) belong to `ostrel-crypto` and are not part of this decision.

**Client secrets.** Only argon2id hashes are accepted. Other argon2 variants and other schemes are rejected at load. New hashes use the `argon2` crate defaults, which are the parameters in the spec's example (`m=19456,t=2,p=1`), and a 16-byte random salt. Verification uses the parameters stored in the hash. A hash read through `hash_env` or `hash_file` has its surrounding whitespace trimmed. An empty secret cannot be hashed.

**Client registry.**

- `clients_files` patterns are expanded in order. Only regular files match, sorted by path, and a file matched by several patterns is read once.
- A pattern that matches no file is accepted. A missing file can only remove Clients, which fails closed.
- A Client id is rejected if it is empty or registered twice anywhere. A federation entry name a Client lists is rejected if `auth.client.federation` does not define it.
- A Client configured with `private_key_jwt` fails the load until M5 supports it. It is not silently ignored.
- File listing and reading reach the registry as plain function parameters (`expand_clients_files` and `read_clients_file` in production).

**Federation.**

- The entry is chosen by the assertion's unverified `iss`. Two entries trusting the same issuer are rejected at startup.
- Federation entries have no `algorithms` key, so they accept the default set: RS256, PS256, ES256 and EdDSA [SD].
- An assertion goes through these steps, and the first refusal wins, so a refused algorithm never triggers a key fetch:
  1. algorithm;
  2. keys;
  3. signature;
  4. claims, with the entry's `clock_skew`;
  5. `condition`;
  6. `client_id`;
  7. a sent `client_id` parameter must equal the mapped id;
  8. registry: the Client must be registered and enabled, and list the entry.
- A CEL evaluation error refuses the assertion, as decided in ADR 0044.
- Key sets are fetched lazily; there is no background task.
  - The first use fetches. A set older than `refresh_interval` is fetched again, and so is a set lacking the token's `kid`.
  - No two fetch attempts for one issuer are closer than `min_refetch_interval`, failed attempts included. Within that interval a known kid is served from the cached keys and an unknown kid is refused.
  - A failed fetch keeps the previous keys.
  - A clock that went back counts as no time elapsed.
- The spec gives federation entries no JWKS settings. They use `auth.user.jwks` (`refresh_interval`, `min_refetch_interval`, `fetch_timeout`), or its defaults when `auth.user` is absent [SD].
- Without `jwks_uri`, the JWKS URL comes from OIDC discovery under the configured issuer.
- `jwks_bearer_token_file` is read, trimmed, before every request, because projected tokens rotate.
- Redirects are not followed, so a configured URL cannot lead elsewhere.
- With `jwks_ca_file`, only that CA is trusted for the entry's endpoints. Without it, the operating system's roots are.
- The fetch is a plain function value (`FetchKeySet`): `HttpJwksFetcher::into_fetch_key_set` in production, a scripted function in tests.

**Token requests.**

- Only `grant_type=client_credentials` is accepted.
- Ostrel defines no scopes: a non-empty `scope` is `invalid_scope`, while an empty or blank one requests nothing [SD].
- Exactly one client authentication method is allowed (Basic, body secret, or assertion). Using several is `invalid_request`.
- With Basic, a body `client_id` must equal the Basic one.
- A request with only a `client_id` is `invalid_client`: there are no public clients.
- An assertion type other than `jwt-bearer` is `invalid_request`.
- Every credential, assertion or registry refusal is `invalid_client`.
- A failure of Ostrel's own (clock before the epoch, expiry out of range, signing) is `server_error`, a code [§25.2.1](../spec/25-auth.md) does not list.

**Secrets in output.** `ClientSecret`, `ClientAssertion` and `AccessToken` have redacted `Debug` output. `SigningKeySet`, `GeneratedSigningKey` and `UnverifiedJws` print kids and algorithms only.

## Consequences

- The token endpoint, metadata and JWKS routes (M1-32) call `ClientAuth::issue_token`, `ClientAuth::jwks` and `ClientAuth::validate_access_token`. `ostrel keygen` and `ostrel secret hash` (M1-34) call `generate_signing_key` and `hash_client_secret`.
- The composition root builds one `HttpJwksFetcher` per federation entry, plus the refresh policy from `auth.user.jwks`.
- Owning the JWS parsing means owning its tests. The unit tests cover every refused algorithm, every mismatch between key type and algorithm, and every malformed part.
- A deployment that uses `private_key_jwt` cannot start until M5.
- Lazy refresh means the first request after `refresh_interval` pays for the fetch.
