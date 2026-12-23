# 21a. Postgres backend (`ostrel-backend-postgres`)

The Postgres Backend implements the port of [§19](19-backend-abstraction.md) and passes the whole conformance suite ([§19.6](19-backend-abstraction.md)). Its decisions are those of [ADR 1300](../adr/1300-the-roadmap-continues-past-m11-with-m12-the-postgres-backend.md) and the plan in [`docs/milestones/M12.md`](../milestones/M12.md). It is modelled on [§21](21-backend-redis.md), and what is not a maintainer decision is marked [SD]. Where this section leaves a choice to the implementation, the choice is recorded as an ADR of the implementing stage.

## 21a.1 Supported deployments

- PostgreSQL ≥ 15, a **primary only**. For failover the URL lists several hosts and carries `target_session_attrs=read-write`, so that a connection lands on the primary. A startup check refuses a server below the minimum version, naming the version it found.
- Managed Postgres is supported: the adapter needs plain SQL, PL/pgSQL and `LISTEN`/`NOTIFY`, and no superuser and no extension.
- TLS is rustls with the `ring` provider. It is on when `backend.postgres.tls.enabled` is set or the URL asks for it with `sslmode`, trusts `tls.ca_file` instead of the system roots, and presents `tls.client_cert` when set; a refused server certificate or handshake refuses the start [SD].
- **PgBouncer ≥ 1.21 in transaction mode**, with `max_prepared_statements` above zero, is the supported pooler. The adapter is **always pooler-safe**: it keeps no session state, so it uses `SET LOCAL` only, transaction-scoped advisory locks only (`pg_advisory_xact_lock`), schema-qualified names, and a `SET LOCAL statement_timeout` in each transaction. Nothing in the code is special to a pooler.
- Connection: one pool of command connections (`pool_size`), and `backend.postgres.notifications.connections` connections that `LISTEN` ([§21a.4](#21a4-notifications)).
- Startup checks, besides the server version: the schema is migrated and its layout version is the one the node knows ([§21a.3](#21a3-storage)); and, when notifications are on, the self-test of [§21a.4](#21a4-notifications) passes.
- **A call survives a Postgres failover if every write of it was committed on a replica that is promoted** [SD]. With **asynchronous** replication a write the primary acknowledged and no replica had received is lost with the primary: calls may vanish (a read of one is answered `NOT_FOUND`), dedup records may vanish (a duplicate execution is possible), and quota state resets, exactly as [§22.6](22-clustering-reapers.md) says of Redis. With **synchronous** replication, which the operator configures on the server (`synchronous_commit` and `synchronous_standby_names`), an acknowledged write is on a standby and survives. A call whose writes were replicated in part is the call as the promoted primary has it, and a party reads that state truthfully, as for Redis. An admission whose commit was not confirmed to the node is `Ambiguous` ([§19.5](19-backend-abstraction.md)).

## 21a.2 Functions and time

- Every mutating trait method is **one PL/pgSQL function**, installed by `migrate` into the deployment's schema and called in **one round trip**. The adapter holds no multi-statement client-side transaction.
- Functions obtain time from `now()` inside the function, converted to microseconds, and **never from a node's argument**, except under the `test-clock` feature, where the adapter's test mode passes an offset the function honours ([§19.6](19-backend-abstraction.md)); a build without the feature has no such argument [SD].
- A function calls `pg_notify` inside itself, so a notification is **atomic with the transition**. Postgres delivers it at commit, in commit order, which gives the per-channel order [§19.3](19-backend-abstraction.md) asks for [SD].
- The isolation level is **READ COMMITTED**, with a **written lock order**. The order is an ADR of the stage that implements dispatch and claim, and it must guarantee that two transitions of the same call, in any interleaving, never wait on each other in a cycle: the call row is locked first, queues are locked after it, and where no row exists to lock a transaction-scoped advisory lock stands in. This section does not state the order; it names that it exists.
- A claim reads a queue with `FOR UPDATE SKIP LOCKED`, so racing claimers pass over what another holds, and the claim's order guarantees ([§19.3](19-backend-abstraction.md)) hold for the entries it does take [SD].
- A transaction that a serialization failure (`40001`) or a deadlock (`40P01`) rolled back left nothing written, and is `BackendError::NotExecuted` ([§19.5](19-backend-abstraction.md)); the node retries it with the same identifiers, as it does for any `NotExecuted`.
- Function list: one for each mutating method of the trait, named in the implementing stages' ADRs [SD]. Opaque blobs (the policy snapshot, payloads, forwarded attributes) are stored as `bytea` that functions never parse [SD].

## 21a.3 Storage

- **A schema for each deployment**: `backend.postgres.schema`, default `ostrel` [SD]. Every object the adapter creates lives in it, and every reference is schema-qualified or follows a `SET LOCAL search_path`. One database can host several deployments, and a deployment is removed by dropping its schema.
- The tables are summarised here and listed in [Appendix G](g-postgres-schema.md). The shape is:
  - a **meta table** holding the layout version;
  - the **contract** tables (revisions, blobs and the change log), the **node** and **registration** tables, and the **queue** tables of invocations;
  - the **call** tables (records, attempts, outcomes, results, dedup records, quota state);
  - the **stream** tables, the **DEK** table and the **audit** table;
  - the **expiry** table, claimed with `SKIP LOCKED` ([§19.4](19-backend-abstraction.md)).
  
  The columns, the indexes and the names are decided by the implementing stages and recorded as ADRs [SD].
- The layout version is written in the meta table by `migrate`. `migrate` runs **plain SQL embedded in the crate**, under a transaction-scoped advisory lock, so that two nodes that run it at once leave one layout, and it is idempotent. It creates or replaces the functions and records `LAYOUT_VERSION`. There is no migration framework. A node refuses to start on an unmigrated schema or on a layout newer than its own, as `check_layout` says ([§19.3](19-backend-abstraction.md)); future layouts provide forward migrations, as for Redis.
- Every expiring record carries `expires_at` and is read lazily ([§19.1](19-backend-abstraction.md) rule 5). A table and an index serve the active expiry of [§19.4](19-backend-abstraction.md). `native_expiry` is reported as the adapter decides and records, which on Postgres is partial at best [SD].

## 21a.4 Notifications

- `backend.postgres.notifications.enabled` (default true). When true, the adapter reports `notifications: true`.
- **Channels.** Postgres limits an identifier to 63 bytes, which an Ostrel channel name ([§22.4](22-clustering-reapers.md)) may exceed. The adapter therefore uses a **fixed set of Postgres channels**, and the Ostrel channel is mapped to one of them by a hash of its name [SD]. The payload of a notice carries the Ostrel channel and the event, and the adapter routes it to the subscribers of that channel. The number of Postgres channels and the encoding of the payload are decided by the implementing stage [SD].
- **Listen connections.** `notifications.connections` connections `LISTEN` (default 1). Each Postgres channel is assigned to one of them by hash, as [§21.1](21-backend-redis.md) assigns channels to pub/sub connections [SD].
- A listen connection that drops is reopened at once and then after a delay that doubles up to a bound the adapter sets. Each subscription holding a channel of it is told `Interrupted` when it drops and `Resumed` once it listens again; a subscription made while it is down starts `Interrupted` [SD], as [§21.1](21-backend-redis.md) says of Redis.
- **A direct URL.** `notifications.url_env` or `notifications.url_file` gives the listen connections a URL of their own. A pooled main URL with a direct listen URL keeps notifications on behind a transaction pooler, because `LISTEN` needs a session the pooler would not keep.
- **Notifications off.** With `enabled: false` the adapter reports `notifications: false`, and `subscribe` is refused as `Invalid`. The node then runs on its polling fallbacks ([§22.4](22-clustering-reapers.md)). The core rule that goes with it: **a node never subscribes on a Backend whose capabilities say it publishes nothing** ([ADR 1300](../adr/1300-the-roadmap-continues-past-m11-with-m12-the-postgres-backend.md)). A party of a polling-only node polls at `poll_interval`, is never "delivering" in the sense of [§22.4](22-clustering-reapers.md), and so never meets the doubling poll.
- **The self-test.** At startup, with notifications on, the adapter listens on a drawn channel, sends a notice on it over a command connection, and refuses the start when the notice does not arrive within `command_timeout`; the error names `backend.postgres.notifications`. The same test runs after every listen reconnect, and a failure holds `Interrupted` for the subscriptions until a test passes [SD].

## 21a.5 Operational notes

- Autovacuum matters on the hot tables (calls, queues and the expiry table, which churn on every call). The operations guide names the settings [SD].
- Least privilege: the role the nodes use **owns only the deployment's schema** and needs no superuser and no other privilege on the database. The operations guide gives the grants [SD].
- Sizing is dominated by payloads, cached results (dedup) and stream windows, as [§21.5](21-backend-redis.md) says of Redis; the operations guide gives a formula [SD].
- Polling-only operation notices a change later than notifications do. The operations guide recommends a shorter `poll_interval` for it and states the cost of that [SD].
