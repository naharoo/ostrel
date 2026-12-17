# 0670. The jti of an assertion is used up after the Client's bucket is spent, so a throttled assertion may be sent again

- Status: Accepted. Amends [0582](0582-the-jti-of-a-private-key-jwt-assertion-is-kept-on-the-node-until-its-expiry-in-a-cache-of-100000-that-refuses-new-assertions-when-full.md)
- Date: 2026-12-17

## Context

[0582](0582-the-jti-of-a-private-key-jwt-assertion-is-kept-on-the-node-until-its-expiry-in-a-cache-of-100000-that-refuses-new-assertions-when-full.md) says a refused assertion does not use its `jti` up, and the token endpoint's client bucket is spent by the Client the credential authenticates ([ADR 0586](0586-the-client-bucket-of-the-token-endpoint-is-spent-by-the-client-the-credential-authenticates.md)), which is known only once the assertion verified. The `jti` was remembered inside that verification, before the bucket could refuse the request `temporarily_unavailable`. A request refused for its Client's rate was therefore a replay when sent again after `Retry-After`, and, with the bucket decided after the cache was filled, only the per-source bucket bounded how fast one Client could fill the replay cache from many addresses, which refuses every other Client of the node `assertion_cache_full`.

## Decision

- The assertion is verified first, in every check but the replay check; then the Client's bucket is spent; then the `jti` is checked and remembered, in one step that checks and inserts, as before. A request refused by the bucket has left its `jti` unused, and one refused by the replay check has spent a token of its Client's bucket, as any request that authenticated does.
- A Client's replay cache entries are therefore bounded by its bucket: a Client with `token_rate_per_second` r and a `token_burst` b makes at most b plus r per second entries, each kept for at most five minutes.

## Consequences

A throttled Client sends its assertion again after the wait it was told, with no new signature. A cache full of one Client's assertions needs that Client's bucket to allow them. The `jti` of a federated assertion is not remembered, as before.
