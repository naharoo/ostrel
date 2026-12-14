# 0364. A control port that asks no token admits a request without one as an admin

- Status: Accepted
- Date: 2026-12-14

## Context

[§5.2](../spec/05-binary-subcommands.md) says `ostrel dev` has no login and all roles, yet an open control auth still refused a request that carried no bearer header, so a dev node asked for a token it then ignored.

## Decision

`ControlAuth::asks_no_token` is true for an open control auth only. When it is, a request with no usable `Authorization` header, or none at all, is authenticated as the principal `dev` with the admin role, and nothing is audited as denied. A control auth built from issuers is unchanged: a missing or malformed header is a 401 and a `control.denied` record.

## Consequences

A dev node's control port is as open as its data listeners. The decision is made in the auth type, so no route can forget it, and a production node cannot reach it without the config that builds an open auth, which only the dev subcommand does.
