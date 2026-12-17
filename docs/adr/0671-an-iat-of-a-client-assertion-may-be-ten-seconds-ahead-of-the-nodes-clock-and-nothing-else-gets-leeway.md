# 0671. An iat of a client assertion may be ten seconds ahead of the node's clock, and nothing else gets leeway

- Status: Accepted. Amends [0581](0581-a-private-key-jwt-assertion-is-checked-with-no-clock-skew-an-expiry-of-at-most-five-minutes-a-subject-equal-to-its-issuer-and-a-jti.md)
- Date: 2026-12-17

## Context

[0581](0581-a-private-key-jwt-assertion-is-checked-with-no-clock-skew-an-expiry-of-at-most-five-minutes-a-subject-equal-to-its-issuer-and-a-jti.md) refuses a `nbf` or an `iat` ahead of the node's clock, with no skew. A third-party client of RFC 7523 that fills `iat` from its own clock is refused, intermittently, when that clock is a fraction of a second ahead of the node's. The Rust SDK sends no `iat`, so its tests could not show it.

## Decision

- An `iat` up to `ISSUED_AT_LEEWAY` = 10 s ahead of the node's clock is accepted; one second more is refused. The `iat` is not what an assertion's validity rests on: its `exp` is, and `exp` is checked with no skew and at most five minutes ahead.
- `exp` (expired from the second of its `exp`) and `nbf` keep no skew: a leeway there would lengthen the life of an assertion or let it be used before it is valid.
- `ClaimRules` carries the leeway as a field of its own, `issued_at_leeway`, next to `clock_skew`; the larger of the two applies to `iat`.

## Consequences

A Client whose clock is more than ten seconds ahead is refused, and the fix is its clock. The leeway is not configurable.
