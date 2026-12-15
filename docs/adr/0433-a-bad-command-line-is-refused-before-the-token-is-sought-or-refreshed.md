# 0433. A bad command line is refused before the token is sought or refreshed

- Status: Accepted. Amends [0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md)
- Date: 2026-12-15

## Context

[ADR 0419](0419-ostrel-ctl-presents-the-environment-token-else-the-cached-login-and-refreshes-an-expired-one-once.md) put the refresh before the command; the code ran it before the command line was planned, so a command the CLI refuses (`cancel-bulk` without a filter) first asked the control plane and the issuer and could rotate the refresh token. The spec says such a command line is refused before any request.

## Decision

`plan` runs first. Only a planned command seeks the token, refreshes an expired login and reaches the control plane.

## Consequences

A refused command line costs no request and no token rotation.

## Alternatives considered

- None: the spec states the order.
