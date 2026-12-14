# 0316. The keys of an issuer being unavailable are a kind for each issuer

- Status: Accepted. Amends [0308](0308-the-refusal-of-a-user-token-is-said-once-in-an-interval-for-each-kind.md)
- Date: 2026-12-13

## Context

[ADR 0308](0308-the-refusal-of-a-user-token-is-said-once-in-an-interval-for-each-kind.md) throttles the refusal log by kind, with the keys of an issuer being unavailable as one kind. One slot shared by every issuer hid the outage of a second issuer inside the interval and counted it under the first issuer's name.

This ADR amends [ADR 0308](0308-the-refusal-of-a-user-token-is-said-once-in-an-interval-for-each-kind.md).

## Decision

The slot is kept for each issuer the node trusts (the issuers are configured, so the number of slots is bounded), and a refusal of a token no trusted issuer names is the kind of a token that is refused.

## Consequences

An outage of any issuer's keys is said under its own name within the interval. The number of slots is bounded by the configured issuers.
