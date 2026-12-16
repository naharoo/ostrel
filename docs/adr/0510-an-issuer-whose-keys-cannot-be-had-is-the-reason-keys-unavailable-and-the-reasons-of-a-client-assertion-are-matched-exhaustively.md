# 0510. An issuer whose keys cannot be had is the reason keys_unavailable, and the reasons of a client assertion are matched exhaustively

- Status: Accepted. Amends [0498](0498-a-refused-credential-is-counted-once-where-it-is-decided-under-a-surface-and-a-reason-from-closed-sets.md). Amended by [0587](0587-an-assertion-refused-for-a-full-replay-cache-is-counted-under-the-reason-assertion-cache-full.md)
- Date: 2026-12-15

## Context

[0498](0498-a-refused-credential-is-counted-once-where-it-is-decided-under-a-surface-and-a-reason-from-closed-sets.md) mapped an issuer's key set that could not be fetched to `invalid`, so an outage of the issuer read as credential stuffing on the series an operator alerts on for a client guessing a secret. It also mapped every error of the token endpoint's client lookup and federation to `invalid` without looking inside, so an expired assertion, the most likely real refusal at the token endpoint, read as a wrong secret, and a new variant of either error compiled silently as `invalid`. The control port decided its own `missing` and `malformed` outside the one module.

## Decision

- The closed set of reasons gains `keys_unavailable`: the issuer's keys could not be had (the key set not fetched yet, or the fetch failed), so the node could not judge the credential. The set is `missing`, `malformed`, `expired`, `invalid`, `unknown_issuer`, `not_accepted`, `keys_unavailable`. A key the issuer's set does not hold (`UnknownKey`) is a fault of the credential and stays `invalid`.
- The reasons of a federated client assertion and of a client lookup are matched exhaustively, reusing the mappings of the signature and the claims: a malformed assertion is `malformed`, an expired one `expired`, an issuer no entry trusts `unknown_issuer`, unavailable keys `keys_unavailable`; a condition not met, a condition or client-id expression that fails to evaluate, a client id that does not match, a missing issuer and every lookup failure (unknown, disabled, method not allowed, wrong secret) are `invalid`. A new variant of any of these errors fails to compile until it is mapped.
- The control port's unreadable header (absent, not text, no token, not Bearer, empty) is a type of `ostrel-core` whose reason is chosen in the same module as the others.

## Consequences

An alert on `invalid` is no longer fired by an issuer outage, which has a series of its own. An expression of a federation entry that fails to evaluate counts as `invalid`: it is a refusal of the assertion, and the failure is in the node's log.
