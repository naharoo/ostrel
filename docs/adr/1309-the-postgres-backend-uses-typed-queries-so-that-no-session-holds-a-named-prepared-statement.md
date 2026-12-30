# 1309. The Postgres Backend uses typed queries, so that no session holds a named prepared statement

- Status: Accepted. Amended by [1578](1578-the-postgres-backend-prepares-each-function-once-per-session-and-the-pooler-must-be-pgbouncer-1-21-or-later-with-prepared-statement-tracking.md): a session holds one prepared statement for each function
- Date: 2026-12-24

## Context

PgBouncer in transaction pooling may hand each transaction to a different server session. A named prepared statement lives in one session, so a client that prepares and caches statements fails behind a pooler that does not track them.

## Decision

The adapter runs its statements with `query_typed` and `batch_execute`, which use the unnamed statement and the simple protocol, and never `prepare`. Every command runs in its own transaction, and session settings are made with `SET LOCAL`, so no search path, timeout, prepared statement or advisory lock outlives a command. Tests assert that a pooled session holds none of them, and the conformance suite runs behind PgBouncer v1.25 in transaction pooling.

## Consequences

The server parses each statement on every call; the cost is measured by the benchmarks of the milestone, not assumed. The adapter works unchanged with or without a pooler.

## Alternatives considered

Named statements with PgBouncer's `max_prepared_statements`: works only on a pooler that tracks them and ties the adapter to that version.
