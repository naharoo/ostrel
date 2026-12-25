# 1323. The node opens Postgres as it opens Redis, `migrate` opens it without listeners, and the end-to-end harness takes a Backend choice

- Status: Accepted. Amends [1301](1301-the-postgres-config-reads-a-plain-schema-name-and-is-inert-until-its-adapter-reads-it.md)
- Date: 2026-12-25

## Context

`backend.kind: postgres` was refused by the node with "cannot open yet" while the adapter was built. The composition
root (`ostrel`) is the only place that turns a `backend` section into a Backend, and the end-to-end harness
(`ostrel-e2e`) built every cluster on a Redis container: the cluster's public `redis` field is read by more than a
hundred call sites.

## Decision

- **The node opens Postgres from `backend.postgres` as it opens Redis**: settings read from the section (`PostgresSettings::from_section`; a
  section is what the composition root holds, not the whole cluster config), a warning at start when the commands'
  connections, or the listen connections where `notifications.url` gives them a target of their own, are plaintext
  or do not verify the server (`PostgresSettings::warning`, which names the listen connections when they are the
  ones), and the retention of the node. The node starts once and fails when the server cannot be reached; only
  `ostrel migrate` attempts the first connection again, up to four more times with doubling waits
  (`ConnectRetry::FIRST_CONNECTION`), when the failure is `ConnectError::Unreachable`: the only Postgres refusal
  waiting can cure, a refused or a hung connect (the pool's create timeout included) and a refused password, which
  the driver reports the same way. Every other refusal (a server too old, a rejected certificate, a failed
  self-test, a server that answers nothing) is not attempted again.
- **Time follows the Redis adapter.** The clock `open_on` is given is the in-memory Backend's; Postgres keeps the time
  of its own server. A binary built with the `test-clock` feature (the end-to-end node) installs a process clock
  (`install_process_clock`), which every connection made after reads instead of the database, and `ostrel version`
  reports `test_clock: true` for such a build, as it does for the Redis adapter.
- **`ostrel migrate` opens Postgres with `PostgresBackend::connect_for_migration`**: no listen connection and no
  self-test, so a migration through a transaction pooler that allows no `LISTEN` succeeds while the same settings
  refuse to serve. `config check --with-backend` opens it as a node does, because it answers whether a node could
  start on the settings, and the self-test is part of starting.
- **The harness separates what a cluster has on any Backend from what it has on Redis.** A `Deployment` holds the
  nodes, the issuers and every client and responder helper, and knows its Backend by the URL and by its section of the
  node config (`BackendChoice`). A `Cluster` is a `Deployment` on a Redis container and derefs to it, so no existing
  scenario changes; the helpers that read Redis (registrations, credits, attempt leases) stay on `Cluster`. A
  `PostgresCluster` is a `Deployment` on a Postgres container, optionally behind PgBouncer in transaction pooling
  (the release the conformance variants are pinned to).
- **A deployment's schema is its own.** A deployment's tag is a hash of its schema name, so every cluster of the
  harness takes a schema named from a fresh id; scenarios that share a database never share a schema.
- **CI needs no change.** The scenarios live in the one `e2e` test binary and join its three partitions; the
  containers are started by testcontainers on the runner, as the Redis ones are.

## Consequences

A Postgres end-to-end scenario is written like a Redis one, with `PostgresCluster::start(options, route)`. A scenario
that needs the Postgres counterpart of a Redis-only probe (a registration list, an attempt lease) has none yet and
adds it to `PostgresCluster`. A build with `test-clock` reads the process clock the end-to-end node installs instead of the database's time; that a manual clock moves a cluster on Postgres is not shown by any scenario yet.
`config check --with-backend` on a Postgres behind a pooler without a direct listen URL fails with the self-test's
error, which names `backend.postgres.notifications`: that is the answer a node would give.
