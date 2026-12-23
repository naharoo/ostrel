# 1308. The Postgres Backend pools its connections with deadpool-postgres

- Status: Accepted
- Date: 2026-12-24

## Context

The adapter runs every command on a pooled connection and must bound the wait for one, the creation of one and its recycling. The pool is a dependency the dependency policy must allow.

## Decision

`deadpool-postgres` 0.15.0 (MIT OR Apache-2.0, inside the `deny.toml` allow list) on the Tokio runtime. The wait, create and recycle timeouts equal the command timeout, and recycling is `Fast`: a connection is not probed with a query before it is handed out, so a pooler in front sees no extra statement; a connection that broke while idle fails the first command sent on it. A server error is classified by its SQLSTATE; a closed connection carries none and is classified by where it was lost: before any statement that changes data was sent (`BEGIN`, `SET LOCAL`) it is `NotExecuted`, and from the first write on it is `Ambiguous`.

## Consequences

Pool sizing is the `pool_size` of the settings; `notifications.connections` is the number of `LISTEN` connections, which are not pooled. A pool that cannot give a connection within the command timeout is a NotExecuted error, as nothing ran.

## Alternatives considered

`bb8` and `r2d2`: no gain over deadpool for this adapter. A hand-written pool: more code to own for no benefit.
