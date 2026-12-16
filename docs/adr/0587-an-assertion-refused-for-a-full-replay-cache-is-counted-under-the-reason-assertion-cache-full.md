# 0587. An assertion refused for a full replay cache is counted under the reason `assertion_cache_full`

- Status: Accepted. Amends [0498](0498-a-refused-credential-is-counted-once-where-it-is-decided-under-a-surface-and-a-reason-from-closed-sets.md) and [0510](0510-an-issuer-whose-keys-cannot-be-had-is-the-reason-keys-unavailable-and-the-reasons-of-a-client-assertion-are-matched-exhaustively.md)
- Date: 2026-12-16

## Context

A node refuses a new `private_key_jwt` assertion with `temporarily_unavailable` when it holds as many live `jti` values as it may, so that no live `jti` is evicted and replayed. That refusal was not counted: a node that sat at its bound looked healthy to an operator. The closed set of reasons of `ostrel_auth_failures_total` is tagged `[SD]`, so it may grow without changing a sentence that is the maintainer's.

## Decision

- The set of reasons gains `assertion_cache_full`. The token endpoint counts a refusal for a full cache once, under the surface `token`, where it decides it; the match on the assertion's refusals stays exhaustive.
- The answer is unchanged: `temporarily_unavailable`, undescribed.
- A throttled token request is still not counted: it concerns no credential.
- `JtiCache::with_capacity` and `PrivateKeyJwt::with_replay_capacity` make the bound a parameter, `JTI_CACHE_CAPACITY` by default, so the refusal is tested at a bound of a few assertions.

## Consequences

An operator alerts on `ostrel_auth_failures_total{reason="assertion_cache_full"}`. The reason is a limit of the node, not a refused credential: a dashboard that adds every reason counts it among the failures.
