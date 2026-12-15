# 0440. A token answer must be a Bearer token, an interval over the life of the code is refused, a login is expired thirty seconds early, and every answer is read through one bound

- Status: Accepted. Amends [0417](0417-ostrel-ctl-login-is-the-device-authorization-grant-against-an-issuer-that-is-https-or-this-machine.md), [0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md)
- Date: 2026-12-15

## Context

The review of the login found four places where the CLI took more than it should or less than it needed: a `token_type` of `DPoP` or `N_A` was presented as `Bearer`; an `interval` larger than the life of the device code ended with "the device code expired" without a poll; a token with a second left was presented and refused by the node; and the answers of a control plane were read whole (the issuer's already had a bound).

## Decision

- `token_type` is required of a token answer and must be `Bearer` in any case; anything else ends with ``the issuer issued a `<type>` token: only Bearer tokens are accepted`` and caches nothing, on a login and on a refresh.
- An `interval` greater than `expires_in` of the device authorization ends before any poll with `the issuer asks for a wait of <n> s between polls but its device code lives <m> s: the login cannot be completed`. An interval equal to it is polled once. The additions of waits and intervals saturate.
- A login counts as expired **30 s before** the second `expiresAtUnix` names, one constant (`EXPIRY_MARGIN_SECONDS`) behind `Credential::is_expired`, used by the command's chain and by the refresh. A login that names no expiry never is. This moves the boundary [ADR 0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md) fixed at the second itself: the maintainer's call, taken in this round.
- Every answer of a control plane or an issuer, and the credentials file, is read through one bound of 1 MiB (`ANSWER_LIMIT`); more ends with `the control plane at `<url>` answered more than 1048576 bytes`, and a credentials file over it is read as malformed.
- `POST` and the other methods on `/api/v1/login` answer the problem every other route answers, not an empty 405.
- The clock is read as seconds in one place; the exports nothing outside the crate used are narrowed (`LOGIN_PATH`, `CredentialStore::path` to tests, the token chain types to the crate). `TokenSource` stays as the seam of the chain's two sources, kept for the cache's own refusals.

## Consequences

The HTTP clients are still built with `unwrap_or_default` where the builder cannot fail but on a TLS back end that did not initialise; no input reaches a refusal there, so none is written.

## Alternatives considered

- Reading `exp` of the token for the margin: refused, the token is opaque to the CLI.
