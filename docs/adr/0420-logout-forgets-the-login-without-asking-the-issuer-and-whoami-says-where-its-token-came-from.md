# 0420. `logout` forgets the login without asking the issuer, and `whoami` says where its token came from

- Status: Accepted. Amended by [0613](0613-ostrel-ctl-logout-revokes-the-refresh-token-at-the-issuer-s-revocation-endpoint-and-forgets-the-login-whatever.md) (`logout` revokes at the issuer)
- Date: 2026-12-15

## Context

[§29.4](../spec/29-control-plane.md) lists `ostrel ctl logout` and `whoami`. The Admin API's `GET /me` answers `{subject, role, roles}`.

## Decision

- **`logout` removes the entry of the server** from the credentials file, and the file with it when that was the last entry. It prints nothing. A server with no entry, and a machine with no file, succeed silently and write nothing. It asks neither the control plane nor the issuer, and so needs no token. **No revocation call is made**: the access token stays valid until it expires and the refresh token at the issuer until it is revoked there ([DEFERRED](../DEFERRED.md)).
- **`whoami` asks `GET /api/v1/me`** with the token of the chain and prints the answer in the three outputs as every `get` does, with one member added, **`tokenSource`**: `environment` or `cache`. The token is never printed. A control plane that answers 401 says so as every command does.

## Consequences

Logging out of a stolen laptop is not enough: the refresh token is revoked at the issuer. `whoami` is the way to find out which of two tokens a command is using.

## Alternatives considered

- Calling the issuer's revocation endpoint: refused for now, because the discovery document does not require one and a failure to revoke would have to decide whether the local entry stays.
- Printing the source on the error stream: refused, because a script that reads `--output json` wants it in the document.
