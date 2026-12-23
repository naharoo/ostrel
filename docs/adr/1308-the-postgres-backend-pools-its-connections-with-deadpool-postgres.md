# 1308. The Postgres Backend pools its connections with deadpool-postgres

- Status: Accepted
- Date: 2026-12-24

## Context

The adapter runs every command on a pooled connection and must bound the wait for one, the creation of one and its recycling. The pool is a dependency the dependency policy must allow.

## Decision

`deadpool-postgres` 0.15.0 (MIT OR Apache-2.0, inside the `deny.toml` allow list) on the Tokio runtime. The wait, create and recycle timeouts equal the command timeout, and recycling is `Fast`: a connection is not probed with a query before it is handed out, so a pooler in front sees no extra statement; a broken connection fails its command, which is classified by its SQLSTATE.

## Consequences

Pool sizing is the `connections` of the settings. A pool that cannot give a connection within the command timeout is a NotExecuted error, as nothing ran.

## Alternatives considered

`bb8` and `r2d2`: no gain over deadpool for this adapter. A hand-written pool: more code to own for no benefit.
