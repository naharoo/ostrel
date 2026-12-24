# 0613. ostrel ctl logout revokes the refresh token at the issuer's revocation endpoint and forgets the login whatever comes of it

- Status: Accepted. Amends [0420](0420-logout-forgets-the-login-without-asking-the-issuer-and-whoami-says-where-its-token-came-from.md)
- Date: 2026-12-17

## Context

ADR 0420 made `logout` forget the entry and ask nobody, leaving the refresh token valid at the issuer; the row asked for the revocation and for what a failed one does to the local entry.

## Decision

`logout` reads the login; if it holds a refresh token (the long-lived part; a login that holds none has nothing to revoke and asks nobody), it asks the control plane which issuer and client it names, requires that issuer to be the one that issued the login (ADR 0435), reads the issuer's configuration and posts `token`, `token_type_hint=refresh_token` and `client_id` to its `revocation_endpoint` (RFC 7009; https or this machine; a redirect is not followed), a 2xx answer being success. Whatever comes of it, the login is then forgotten on this machine. A revocation that could not be made (the control plane or the issuer cannot be reached, another issuer is named, the endpoint is insecure or answers an error) fails the command, with the exit code of a failed command, saying that the login was forgotten here but not revoked and why; the token is never printed. An issuer that names no revocation endpoint is not a failure: the command succeeds and says so on the error stream.

## Consequences

`logout` needs the network for a login that holds a refresh token; offline it forgets the login and exits non-zero, which a script that wants only the local effect must tolerate.
