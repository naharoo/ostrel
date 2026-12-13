# 0308. The refusal of a user token is said once in an interval for each kind, with the count it left unsaid

- Status: Accepted
- Date: 2026-12-13

## Context

[ADR 0275](0275-a-refused-user-token-is-logged-with-the-values-it-chose-escaped-and-cut-and-its-issuers-keys-are-refreshed-in-the-background.md) logs why a user token was refused, one line for each refused token. A public HTTP listener is where an unauthenticated caller writes one line per request.

## Decision

1. `UserAuth` says a refusal at most once in `REFUSAL_LOG_INTERVAL` (ten seconds, as for a full listener, [ADR 0288](0288-a-listener-that-is-full-says-so-once-then-counts-the-connections-it-refused-each-ten-seconds.md)) **for each kind**: the keys of an issuer being unavailable (`WARN`) is a kind of its own and is never hidden by the refusals of tokens (`INFO`). The line that is said carries `refusals_not_said`, the count it left unsaid since the last line of its kind.
2. The interval runs on a monotonic reading the node chooses (`RefusalLog`, `UserAuth::logging_refusals_by`). Until the composition root hands it the node's clock, a `UserAuth` reads the process's own monotonic clock.
3. What the caller is told is unchanged: the throttle is of the log only.

## Consequences

The log volume of refused tokens is bounded by the number of kinds and the interval. The composition root wires the node's clock in the stage that builds it.

## Amendment (2026-12-13, the review of stage 2 of M5a)

1. **The keys of an issuer being unavailable are a kind for each issuer.** One slot shared by every issuer hid the outage of a second issuer inside the interval and counted it under the first issuer's name. The slot is now kept for each issuer the node trusts (the issuers are configured, so the number of slots is bounded), and a refusal of a token no trusted issuer names is the kind of a token that is refused.
