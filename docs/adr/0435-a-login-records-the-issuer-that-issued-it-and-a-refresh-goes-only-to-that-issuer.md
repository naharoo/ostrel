# 0435. A login records the issuer that issued it, and a refresh goes only to that issuer

- Status: Accepted. Amends [0418](0418-the-login-of-the-cli-is-cached-per-control-plane-in-a-private-file-that-is-written-whole-and-never-read-when-others-can-read-it.md), [0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md)
- Date: 2026-12-15

## Context

A refresh rediscovered the issuer from the control plane at refresh time and posted the stored refresh token to whichever issuer the control plane named then. If the control plane's `auth.control.cli.issuer` changed, or the control URL answered from someone else, the refresh token went to a party that never issued it.

## Decision

- The cache entry gains `issuer`, the issuer the login was made against: `{"servers": {"<url>": {"accessToken", "issuer", "expiresAtUnix"?, "refreshToken"?}}}`. It is required: nothing is released, so there is no migration, and a file without it is the malformed file the CLI already refuses.
- A refresh asks the control plane which issuer it names and compares that with the entry's `issuer`; only if they are the same string does it ask the issuer for its configuration and post the refresh token. Otherwise it ends with `the login to `<server>` was issued by `<issuer>`, which the server no longer names (it names `<now>`): run `ostrel ctl login``, sends the refresh token nowhere and leaves the cache as it was.

## Consequences

A cluster that moves to another issuer costs every person one login. The refresh token never leaves for an issuer that did not issue it.

## Alternatives considered

- Recording the token endpoint instead of the issuer: refused, the endpoint can move without the issuer changing, and the issuer is what the person approved.
