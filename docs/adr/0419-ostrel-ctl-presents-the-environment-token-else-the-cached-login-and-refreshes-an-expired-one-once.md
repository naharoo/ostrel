# 0419. `ostrel ctl` presents the environment token, else the cached login, and refreshes an expired one once

- Status: Accepted. Amended by [0433](0433-a-bad-command-line-is-refused-before-the-token-is-sought-or-refreshed.md), [0435](0435-a-login-records-the-issuer-that-issued-it-and-a-refresh-goes-only-to-that-issuer.md), [0436](0436-a-token-answer-may-name-no-expiry-the-login-then-has-none-and-is-never-refreshed-ahead-of-use.md), [0437](0437-a-refused-refresh-always-says-the-login-could-not-be-refreshed.md), [0440](0440-a-token-answer-must-be-a-bearer-token-an-interval-over-the-life-of-the-code-is-refused-a-login-is-expired-thirty-seconds-early-and-every-answer-is-read-through-one-bound.md)
- Date: 2026-12-15

## Context

[ADR 0414](0414-the-contract-subcommands-take-the-specs-names-and-share-one-control-client-and-one-token-source.md) gave the CLI one token source, `OSTREL_TOKEN`, and left room for a second. [§25.4](../spec/25-auth.md) says `OSTREL_TOKEN` overrides the cache (CI).

## Decision

- **The order**: `OSTREL_TOKEN` when set and not empty, else the cached login of the server. When the environment has a token the cache is **not read**, so a CI job with a bad cache file is not stopped by it.
- **`TokenSource` is fallible**: a source that holds a token it refuses to give (an expired login, a cache others can read) says why, and `token()` returns `Result<Option<Token>, CredentialError>`. `CachedToken` is the second implementation and `TokenChain` the composite; the chain also says where a token came from (`Origin`: environment or cache), which `whoami` shows. `ostrel contract` keeps reading the environment alone.
- **A login is expired from the second `expiresAtUnix` names**, on the node-independent wall clock of the command.
- **An expired login with a refresh token is refreshed once before the command**, unless the environment has a token: the CLI rediscovers the issuer as `login` does, posts `grant_type=refresh_token`, `refresh_token` and `client_id` to its token endpoint, and stores the new access token and expiry; the new refresh token replaces the old, and the old stays when the issuer gave none (RFC 6749 §6). A refresh the issuer refuses ends with `the login to `<server>` could not be refreshed (<error>): run `ostrel ctl login``, **leaves the cache as it was** and asks the control plane nothing. An expired login with no refresh token ends with `the login to `<server>` has expired: run `ostrel ctl login``.
- A machine with no home has no cache to read: the command then says `no bearer token: log in or set `OSTREL_TOKEN``, as before.

## Consequences

A person's first command after a night is slower by a discovery and a token request. A refresh is not retried: a second failure is the person's to read.

## Alternatives considered

- Refreshing on a 401: refused, because it repeats a request, a write among them, that the control plane may have applied.
- Reading the cache first: refused, because a person who sets `OSTREL_TOKEN` means it.
