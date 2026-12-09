# 0202. The keys of every issuer are fetched in the background by a task of `ostrel-auth`

- Status: Accepted
- Date: 2026-12-09

## Context

Step 7 of the startup sequence fetches the JWKS of the configured issuers, retried in the background, without blocking readiness. A node did not: the key-set cache of each issuer fetched on the first token it was asked to check, so that token paid the fetch, and a failed fetch waited for the next token.

## Decision

- The warm-up has one home, `ostrel-auth`: it fetches through the same `JwksCache` and the same fetcher as the lazy path. The node only starts it (`JwksWarmup`), once its clock exists and before it binds a port, and stops it when it drains. It never gates readiness.
- Its targets are the caches a token check of the node reads: the control issuers and the federation entries. The user issuers are not warmed: the data plane rejects every user token until user auth exists, so a fetch into their caches would be read by nothing and would warn every minute for a dead issuer; the work that makes the data plane read them warms them. Each target is warmed by a task of its own, so an issuer that does not answer holds back no other.
- A failed fetch is logged and retried after one second, then after twice the previous wait, never more than one minute, until it succeeds.
- A cache fetches once at a time. A lookup that needs a fetch while one is in flight waits for it and uses its result instead of fetching again, whether the one in flight is the warm-up's or a token's. A lookup whose `kid` the cache holds never waits for a fetch: it is served from the keys the cache holds, so an issuer that is down, or a forged `kid` that started a fetch, cannot stall the tokens of keys already known. A waiter whose fetching lookup is dropped answers `KeysUnavailable`, and the next lookup that is allowed to fetch does so. A lookup that waited for a fetch that failed answers `KeysUnavailable`, as a lookup soon after a failed fetch always did.
- A warm-up fetch is not held to `min_refetch_interval`, which exists to keep forged key ids from flooding an issuer: the node chose to make this fetch. A cache that already holds keys is not fetched again.
- `ostrel-auth` may not depend on the `Clock` port (`dependency-rules.toml`), so the warm-up takes the time it reads and the waits it makes as two functions (`WarmupClock`), which the node builds from its own clock. A retry's wait therefore moves with a clock a test moves.

## Consequences

The first token of a warmed issuer makes no fetch, and a token that arrives during the warm fetch shares it. A node whose issuer is down is ready, and its tokens fail with `KeysUnavailable` until the issuer answers, as the startup sequence says.
