# 1326. The bench host bootstraps the Postgres roles, and the reset drops schemas by prefix and recreates the nodes' schema

- Status: Accepted
- Date: 2026-12-25

## Context

Decision 32 of [M12](https://github.com/naharoo/ostrel/blob/b6fb74620/docs/milestones/M12.md) asks for a least-privilege serving role on the RDS, and the remote rig's
reset must leave the Backend empty, as the unlink does on Valkey. An apply can run no SQL: the AWS provider creates
only the master role, the maintainer's machine cannot reach a database in a private subnet, and a Postgres provider
would have the same problem. ElastiCache has no such gap because its users are API resources.

## Decision

1. **The bootstrap runs on the bench host.** `bench-cluster bootstrap` (run there over SSH by `just bench-aws-up`
   after each apply, because only the host's subnet reaches the database) connects as the master role and makes,
   idempotently: the serving role and the runner role with the passwords of their URLs from
   Secrets Manager; `GRANT <role> TO <admin>` for both, which is what later lets the admin drop what they own and
   create the schema they own; `GRANT CREATE ON DATABASE` to the runner alone, whose in-process benchmarks create
   schemas under `--schema-prefix`; `REVOKE TEMPORARY ON DATABASE … FROM PUBLIC`, so no role can make temporary
   schemas by default; `CREATE EXTENSION pg_stat_statements`; the nodes' schema, `AUTHORIZATION` the serving role,
   the shape [1311](1311-the-serving-role-owns-its-schema-and-holds-nothing-on-the-database.md) names; and, last,
   `pg_stat_statements_reset()`, so the statement counters of a fresh environment start at the bootstrap. The
   serving role gets no `CREATE` on the database: `migrate` only fills the schema it owns.
2. **The reset drops by prefix.** `bench-cluster drop-schemas` (the reset's clearing step) drops every schema whose
   name begins with a prefix of `BENCH_DROP_SCHEMA_PREFIXES` — the nodes' schema and the harness's `bench_` family —
   and never the server's own (`public`, `information_schema`, `pg_*` are excluded in the SQL whatever the prefixes
   say), then recreates the nodes' schema empty, owned by the serving role, so the migrate task that follows only
   fills it. A prefix must be the start of a plain schema name and at least three characters long, so a one-letter
   slip cannot sweep schemas that are not the bench's.
3. **Secrets stay off command lines.** psql connects through `PGHOST`/`PGUSER`/`PGPASSWORD` (with
   `PGSSLMODE=verify-full` always, against the region's RDS certificate bundle in `PGSSLROOTCERT`), SQL arrives on
   stdin, and the passwords the bootstrap writes into SQL are the alphanumeric ones the apply
   drew, validated before they are embedded. On an error psql echoes the failing statement, which can hold a
   password: the bootstrap holds psql's stderr back and masks every `PASSWORD` clause before anything reaches the
   terminal. On Postgres the host's policy also grants it the nodes' URL secret, which
   the bootstrap parses the serving password from; the memberships above make the admin URL it already reads strictly
   stronger, so this widens nothing.

## Consequences

A fresh environment is usable right after `just bench-aws-up` with no manual SQL; a reset leaves roles and grants in
place and recreates only state. The bench host needs psql, which cloud-init installs. The first real apply must show
that PostgreSQL 18 on RDS grants the creator ADMIN OPTION on created roles as PostgreSQL 16+ documents, and that the
Amazon Linux 2023 package name (`postgresql17`, with fallbacks) exists; both sit in the runbook's unverified list.

## Alternatives considered

A Postgres provider in the tofu project: cannot reach the private subnet from the maintainer's machine, and would put
role passwords in the state twice. Creating roles from the migrate task: `migrate` runs as the serving role, which
must not create roles. A `drop-schemas` subcommand in the harness: the reset already runs on the host beside psql, and
[TESTING.md](../TESTING.md) keeps `unlink` Redis's.
