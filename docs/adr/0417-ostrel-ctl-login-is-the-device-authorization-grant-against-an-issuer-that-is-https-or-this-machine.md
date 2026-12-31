# 0417. `ostrel ctl login` is the device authorization grant against an issuer that is https or this machine

- Status: Accepted. Amended by [0434](0434-the-issuers-configuration-must-name-the-issuer-asked-for-and-a-refused-configuration-is-an-error.md), [0436](0436-a-token-answer-may-name-no-expiry-the-login-then-has-none-and-is-never-refreshed-ahead-of-use.md), [0439](0439-auth-control-cli-takes-the-scopes-the-login-asks-for-the-audience-stays-unserved.md), [0440](0440-a-token-answer-must-be-a-bearer-token-an-interval-over-the-life-of-the-code-is-refused-a-login-is-expired-thirty-seconds-early-and-every-answer-is-read-through-one-bound.md)
- Date: 2026-12-15

## Context

[§25.4](../spec/25-auth.md) has `ostrel ctl login` use the device authorization grant (RFC 8628) or loopback PKCE where the IdP lacks it; [decision 13 of M6](https://github.com/naharoo/ostrel/blob/ed92c607d/docs/milestones/M6.md) builds the device grant and defers loopback PKCE. The spec leaves the scope, the polling, the secure-transport rule and the discovery parsing open. The node's own issuer discovery in `ostrel-auth` reads a JWKS location and lives in a crate the CLI's login has no business in.

## Decision

- **The flow**: read `{issuer, clientId}` from `GET /api/v1/login` of `--server` ([ADR 0416](0416-the-control-port-tells-anyone-the-issuer-and-the-client-id-the-cli-logs-in-with.md)); read `{issuer}/.well-known/openid-configuration`; post `client_id` and `scope=openid` to its `device_authorization_endpoint`; print `To log in, open <verification_uri> and enter the code <user_code>` (and `Or open <verification_uri_complete>` when the issuer gave one) **to the error stream**; poll its `token_endpoint` with `grant_type=urn:ietf:params:oauth:grant-type:device_code`; print `logged in to <server>` to the output stream.
- **Polling**: the wait precedes every poll and is the interval the issuer gave (5 s when it gave none, never under 1 s, so that an interval of 0 cannot make a loop without a pause). `authorization_pending` waits again; `slow_down` adds 5 s to the interval for the rest of the login (RFC 8628 §3.5); `access_denied` ends with `the login was denied at the issuer`; `expired_token` and the code's own life (`expires_in`) end with `the device code expired before the login was approved: run `ostrel ctl login` again`; any other error ends with `the issuer refused the login: <code>`. The code's life is the sum of the waits: a poll is made only when the waits so far and the next one do not exceed `expires_in`. The poll exactly at `expires_in` is made.
- **Waiting is an injected `Sleeper`** (the runtime's timer in the binary, a recorder in tests), so a test never waits in real time and asserts the exact intervals asked.
- **The issuer is `https`, or on this machine** (`localhost`, or a loopback address over `http`); so is every endpoint its configuration names. Anything else is refused before it is asked, saying that the login would cross a connection others can read.
- **The scope is `openid` alone**: the config names no scopes, and `offline_access` is refused by issuers that do not know it. A refresh token is kept when the issuer gives one.
- **An issuer without a `device_authorization_endpoint`** is refused with `the issuer `<url>` offers no device authorization grant: use `OSTREL_TOKEN` (a login through a browser on this machine is not supported)`. An issuer without a `token_endpoint` is refused too.
- The OpenID configuration is read by the CLI itself, for the two endpoints it needs: `ostrel-auth` reads the document to find a JWKS location, for a node verifying tokens; the CLI wants two endpoint names, and sharing a parser would couple a person's command line to the node's verification path for a few lines of JSON.
- A request to the issuer or the control plane for a login is limited to 30 s.

## Consequences

A login needs a terminal that can print and a person with a second device. A control plane whose IdP has no device grant is operated with `OSTREL_TOKEN` until loopback PKCE is built ([DEFERRED](../DEFERRED.md)). A login against a local issuer in a test needs no TLS.

## Alternatives considered

- Polling before the first wait: refused, because RFC 8628 has the client wait the interval between polls and a first poll can only be pending.
- Stopping on the clock rather than on the sum of the waits: refused, because the sum is what the sleeper asked and a test can read it.
