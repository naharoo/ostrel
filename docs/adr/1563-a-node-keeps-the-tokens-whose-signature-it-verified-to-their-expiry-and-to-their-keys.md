# 1563. A node keeps the tokens whose signature it verified, to their expiry and to their keys

- Status: Accepted
- Date: 2026-12-29

## Context

The research round profiled the node at 64 calls in flight: verifying the ES256 signature of the token of every call took 14-19 % of the node's CPU, and a caller presents the same token for as long as it lives (`benchmarks/deferrals-research.md`, "Report"). The maintainer decided on 2026-12-29 that a cache of verified tokens is built. Revocation is not a property of these tokens: a token is valid until its `exp`, and a Client disabled since issuance is refused by the registry check that runs after the cache.

## Decision

- A node keeps the result of verifying a token: the attributes of a bearer token of User and Control auth, and the `client_id` and expiry of a Client access token. The key is the SHA-256 digest of the token, never the token.
- An entry lives no longer than the `exp` of its token, read against the injected clock at the instant of the lookup (a token is verified again from the instant it expires, where verification itself allows the clock skew beyond it).
- The cache is bounded: `auth.token_cache.capacity` entries (1024 by default, `0` keeps none, one million at most) and the entry used least recently goes first.
- An entry is inserted only after the signature, the audience and the time claims verified, so a token that fails verification takes no place and cannot push a good entry out: a flood of forged tokens costs the node the verifications it always cost, and nothing more.
- An entry is tied to the keys it was verified under. The key-set caches of a node count their changes (a refetch that brings the same keys is no change) into one counter, and an entry holds the value of that counter read in the same lock acquisition that confirms the keys it was verified with are still the keys held; a rotation or removal of a key moves the counter and every entry verified before it is dropped when found. No arithmetic over two reads remains: a refresh that lands during a verification keeps the token out of the cache or leaves it stale-marked, never panics.
- Client access tokens are signed by the node's own keys, which never change while the process lives, and take no generation. The tokens of a federation's issuers and the client assertions of `private_key_jwt` are not kept.

## Consequences

Measured on the rig, five alternating rounds a side of the unary call at 64 in flight, node on two CPUs, the node's CPU per call and the rate of calls, median [min-max]:

| | CPU per call | calls per second |
|---|---|---|
| before | 884 [875-905] us | 1 240 [1 128-1 248] |
| after | 642 [624-654] us | 1 426 [1 400-1 436] |

The node's CPU per call falls by 27 %. A token revoked at its issuer stays accepted by a node holding it until its `exp`, as it was accepted until then before; the lifetime of the token is the bound, and `auth.token_cache.capacity: 0` turns the cache off.

A key removed from an issuer's key set is noticed when the node next refreshes the key set (user issuers every `auth.user.jwks.refresh_interval`, control issuers every 10 minutes, fixed), not when a cached token is presented again: a hit does not read the key set, and making it do so would give back the gain. Until the refresh, the tokens verified under the removed key stay accepted, up to their `exp`. The operator's guide says both.

## Alternatives considered

- Trusting `exp` alone: a key removed because it leaked would go on vouching for the tokens it signed.
- Keeping unverified tokens to count them: a flood of forged tokens would evict the good ones.
