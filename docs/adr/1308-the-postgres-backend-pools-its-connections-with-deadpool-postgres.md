# 1308. The Postgres Backend pools its connections with deadpool-postgres

- Status: Accepted
- Date: 2026-12-24

## Context

The adapter runs every command on a pooled connection and must bound the wait for one, the creation of one and its recycling. The pool is a dependency the dependency policy must allow.

## Decision

`deadpool-postgres` 0.15.0 (MIT OR Apache-2.0, inside the `deny.toml` allow list) on the Tokio runtime. The wait, create and recycle timeouts equal the command timeout, and recycling is `Fast`: a connection is not probed with a query before it is handed out, so a pooler in front sees no extra statement; a connection that broke while idle fails the first command sent on it. A server error is classified by its SQLSTATE; a closed connection carries none and is classified by where it was lost: before any statement that changes data was sent (`BEGIN`, `SET LOCAL`) it is `NotExecuted`, and from the first write on it is `Ambiguous`. A server that went silent never applies its own `statement_timeout`, and TCP keepalive takes hours to notice it, so each command of a serving node (a call of a function, the database time, the layout version, a notice) is also bounded on the client, at twice the command timeout so that a server that is alive cancels the statement first and its own error is kept: a command that has not finished by then drops its connection from the pool and fails as `CommandUnanswered`, `Ambiguous` when it may have run and `NotExecuted` when it only reads. A migration is not bounded on the client, as it runs many statements.

## Consequences

Pool sizing is the `pool_size` of the settings; `notifications.connections` is the number of `LISTEN` connections, which are not pooled. A pool that cannot give a connection within the command timeout is a NotExecuted error, as nothing ran.

## Alternatives considered

`bb8` and `r2d2`: no gain over deadpool for this adapter. A hand-written pool: more code to own for no benefit.
