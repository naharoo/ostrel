# 1310. Migrations run in one transaction under a transaction-scoped advisory lock

- Status: Accepted
- Date: 2026-12-24

## Context

Nodes of one deployment may migrate at once, and the schema may be shared by deployments in one database.

## Decision

`migrate` runs in one transaction and takes `pg_advisory_xact_lock` keyed by a hash of `ostrel.migrate:<schema>`. The lock ends with the transaction, so a lost connection can never leave it held, and it works behind a transaction pooler. Deployments in different schemas never wait for each other. The schema is created only when missing, by a `DO` block, because `CREATE SCHEMA IF NOT EXISTS` checks the create privilege first. Every SQL part is idempotent and names its objects with the schema, never through `search_path`. A layout newer than the node's is a Conflict, an older one without a path is refused, and a refused migration changes nothing as its transaction is dropped.

## Consequences

Later stages add their SQL as parts in `migrations.rs`. A migration runs under the command timeout like every other transaction (`SET LOCAL statement_timeout`): a node that waits for the lock longer than that fails with `NotExecuted` (the server cancels the wait), having installed nothing, instead of hanging behind a stuck lock holder, and the operator retries. A statement of a migration that needs longer than the command timeout fails the same way until the operator raises `backend.postgres.command_timeout`.

## Alternatives considered

Session-level `pg_advisory_lock`: breaks behind a transaction pooler and survives a failed unlock.
