# 1324. The bench rig labels each Postgres row by what it measured and tells the poll of a pooled one

- Status: Accepted. Amends [1202](1202-the-benchmark-bodies-run-on-a-crate-internal-rig-trait-and-the-remote-rig-refuses-at-the-command-line-what-it-cannot-honour.md)
- Date: 2026-12-25

## Context

The bench rig runs on Postgres (decision 27 of the milestone: `--backend memory|redis|postgres|all`, every benchmark but
`decomposition`, `slow-backend` through the TCP relay). The record's rows are Postgres durable, with
`synchronous_commit=off`, and through PgBouncer polling-only at a `poll_interval` of 1 s and of 100 ms. The spec and the
milestone are silent on how a row is named, on what an in-process benchmark is called when a pooler is asked for, on
the poll of a pooled row, and on what the remote rig refuses beside Postgres. A reader of the record attributes a figure
to the label it carries, so each choice below is the one that never lets a figure carry a label it did not earn.

## Decision

1. **Labels.** A row is labelled by the route and the commit it ran with: `postgres` (direct, durable),
   `postgres-async`, `postgres-pgbouncer` and `postgres-pgbouncer-async`. A row of the remote rig is labelled
   `postgres` whatever the far side's pooling or durability: the rig starts no server and cannot check either.
2. **In-process rows are labelled by what they measured.** The benchmarks that call the Backend port in process
   (`claim`, `revision-sweep`, `branches`, `waiters`, `herd`) always connect straight to the server, with
   `--postgres-route pgbouncer` as without. Their rows are labelled `postgres` or `postgres-async`, and one line before
   them says the pooler is bypassed. They are not run through the pooler: the in-process stack would need its own
   pooler and its own polling-only settings, which nothing in the record asks for.
3. **The poll of a pooled row.** Nodes behind PgBouncer poll every second, the node's own default and the first row of
   the record, unless `--poll-ms` says otherwise; the run header tells the interval and where it comes from, so the 1 s
   and the 100 ms rows are told apart. `--poll-ms` applies to every Backend of a run, but the default of a pooled row
   applies to that row alone: in a `--backend all` run the Redis and direct Postgres rows keep the harness's interval.
4. **`--backend all`** is memory, Redis and Postgres, and takes the Postgres flags. `both`, which predates this work,
   stays Redis and memory. The remote rig refuses `all` as it refuses `memory` and `both`.
5. **`--schema-prefix`** is the remote rig's prefix of the schemas the in-process benchmarks create, where
   `--key-prefix` is Redis's; each is refused beside the other Backend. It must be the start of a schema name, short
   enough that the benchmark's name, an id and one joining underscore fit in 63 bytes (36 bytes at most), and it ends in
   `_`: a grant over `prefix*` would otherwise also cover every other schema that begins with it.
6. **The remote rig refuses** `--postgres-route`, `--postgres-synchronous-commit` and `--backend all`, the first two each with
   their own sentence and `--backend all` with the one `--backend memory` and `--backend both` get, beside the refusals [1202](1202-the-benchmark-bodies-run-on-a-crate-internal-rig-trait-and-the-remote-rig-refuses-at-the-command-line-what-it-cannot-honour.md)
   lists, because it starts no server.
7. **Readings.** A local Postgres row tells, as `valkey over` does on Redis, the difference over its window of the
   statistics of the database and of `pg_stat_statements` (the harness's own statements left out by their text) and of
   the CPU the container's cgroup counted, read by `psql` and `cat` in the container. Each reading counts what it
   counts and no more: the cgroup CPU window includes the reading's own two `psql` executions; `commits` and the
   other counters of `pg_stat_database` include the reading's own transactions and are flushed lazily by each backend,
   so the last moments of a window may be missing from them; `statements` counts every statement the server ran,
   `BEGIN` and `COMMIT` among them (utility statements are tracked), so a large share of them are not calls of Ostrel to a
   function. A rig that did not start the server reads none of it.

## Consequences

The record's Postgres rows are told apart by the label and the header, and an in-process figure cannot be read as a
pooled one. The in-process benchmarks measure no pooler cost; the record says so in its one line. A run that wants a
pooled in-process figure needs a design this ADR does not make.
