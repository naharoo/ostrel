# 0586. The client bucket of the token endpoint is spent by the Client the credential authenticates

- Status: Accepted. Amends [0224](0224-the-token-endpoints-limits-are-configured-by-two-keys-and-bucketed-by-source-address-and-claimed-client-id.md)
- Date: 2026-12-16

## Context

The per-client bucket was charged with the `client_id` a request claimed, before its credential was checked. A source could name another Client's id and, at the steady rate of one source, keep that Client from a token. Charging after authentication gives up the bound a claimed bucket put on guessing one secret from many addresses.

## Decision

- The per-client bucket is charged once the credential has authenticated a Client, with that Client's id. A request whose credential is refused spends no Client's bucket, whatever `client_id` it claims; it is answered with the refusal of its credential, not with `temporarily_unavailable`.
- The per-source limit is charged for every request as before, so one source is still bounded in the credentials it can try. The auth that admits anyone has no credential to check and charges the claimed `client_id` as before.
- A Client that authenticates and exceeds its bucket is answered `temporarily_unavailable` with its `Retry-After`, as before.

## Consequences

Guessing one Client's secret from many addresses is no longer slowed by a bucket of that Client; each address is bounded by its own source bucket, and `ostrel_auth_failures_total` counts the refusals. The maintainer chose this cost over the targeted Client's loss of tokens.
