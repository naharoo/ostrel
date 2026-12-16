# 0439. auth.control.cli takes the scopes the login asks for; the audience stays unserved

- Status: Accepted. Amends [0416](0416-the-control-port-tells-anyone-the-issuer-and-the-client-id-the-cli-logs-in-with.md), [0417](0417-ostrel-ctl-login-is-the-device-authorization-grant-against-an-issuer-that-is-https-or-this-machine.md)
- Date: 2026-12-15

## Context

[ADR 0416](0416-the-control-port-tells-anyone-the-issuer-and-the-client-id-the-cli-logs-in-with.md) said the discovery carries no scopes or audience "because the config has neither". That is true of `auth.control.cli`, but not of the config: `auth.control.ui` has a `scopes` key (default `[openid]`), and the control issuer that `cli` names has `audiences`. The login asked `openid` alone. On an issuer that gives a refresh token only for `offline_access`, or that picks the audience of the access token from the scope (Entra ID `api://…/.default`), a login succeeds and yields a token the node refuses, so every command ends with a 401 after a "successful" login.

## Decision

- `auth.control.cli` gains an optional `scopes`, a list of texts defaulting to `[openid]`, as `auth.control.ui` has. The canonical config always writes it.
- `GET /api/v1/login` serves it as `scopes`; the CLI sends it space-joined as `scope` in the device authorization request. A control plane that serves none (an older one) is asked `openid`; a `scopes` that is not a list of texts ends the login with `the issuer's login discovery answer has no `scopes``. The refresh grant names no scope: the issuer keeps the scope of the login (RFC 6749 §6).
- The audience is still not served: `audiences` belongs to the control issuer, not to the CLI client, and an issuer that takes the audience as a request parameter (Auth0 `audience`) still issues a token the node refuses. That stays a row of `docs/DEFERRED.md` with its real cost.

## Consequences

An operator whose issuer needs `offline_access` or a scope that selects the audience writes it in `auth.control.cli.scopes`.

## Alternatives considered

- Serving the control issuer's first audience: refused, which audience a login needs is the issuer's convention and not derivable from the config.
