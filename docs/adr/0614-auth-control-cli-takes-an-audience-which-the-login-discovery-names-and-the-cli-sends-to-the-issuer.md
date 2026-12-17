# 0614. auth.control.cli takes an audience, which the login discovery names and the CLI sends to the issuer

- Status: Accepted
- Date: 2026-12-17

## Context

ADR 0439 left the audience unserved because `auth.control.cli` had none; an issuer that takes the audience as a request parameter (Auth0) gives a login that succeeds and a token the node refuses on every command.

## Decision

`auth.control.cli.audience` (optional, refused where empty) is named in `GET /api/v1/login` as `audience` when set and absent otherwise. The CLI sends it as `audience` with the device authorization request and with the authorization request of the PKCE flow; an audience of a type other than text in the answer is refused naming the field. A scope that selects the audience (Entra ID) is still written in `scopes`.

## Consequences

One more optional key in the discovery answer, which a CLI of an earlier release ignores.
