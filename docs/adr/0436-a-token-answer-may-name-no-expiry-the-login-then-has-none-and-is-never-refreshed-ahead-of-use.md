# 0436. A token answer may name no expiry: the login then has none and is never refreshed ahead of use

- Status: Accepted. Amends [0417](0417-ostrel-ctl-login-is-the-device-authorization-grant-against-an-issuer-that-is-https-or-this-machine.md), [0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md)
- Date: 2026-12-15

## Context

RFC 6749 §5.1 only recommends `expires_in`. A login failed after the person had approved when the issuer left it out, and a refresh whose answer left it out threw the answer away after the issuer had rotated the refresh token, so the cache kept a dead one.

## Decision

- `expires_in` is optional in a token answer. Without it the cache entry has no `expiresAtUnix`: the access token is presented until a control plane refuses it, and is **never refreshed ahead of use**. A 401 to such a login ends as every 401 does, with `log in or set `OSTREL_TOKEN` to a token the control plane accepts`.
- A refresh stores the new access token and the new refresh token (the old one when the issuer gave none) in the same write, and nothing between the issuer's answer and that write can fail on the shape of the answer.
- The device authorization answer still requires `expires_in`: it bounds the login.

## Consequences

An issuer with no lifetime gives a login that ends only by a 401 and a new login. No lifetime is invented from the token's own claims.

## Alternatives considered

- Reading `exp` from the token, or a default lifetime: refused, a guess either refreshes too late or too early, and the token is opaque to the CLI.
