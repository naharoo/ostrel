# 0437. A refused refresh always says the login could not be refreshed

- Status: Accepted. Amends [0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md)
- Date: 2026-12-15

## Context

Only an issuer error that was neither `access_denied` nor `expired_token` ended a refresh with the text [ADR 0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md) names; those two printed that the login was denied or that the device code expired, which has nothing to do with a refresh.

## Decision

Every error code of the issuer's answer to a refresh ends with `the login to `<server>` could not be refreshed (<code>): run `ostrel ctl login``, leaves the cache as it was and asks the control plane nothing. The device grant keeps its own texts for `access_denied` and `expired_token`.

## Consequences

The text of a refusal does not depend on the code; the code is in the parentheses.

## Alternatives considered

- None.
