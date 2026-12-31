# 1300. The roadmap continues past M11 with M12, the Postgres Backend

- Status: Accepted. Amends [0001](0001-product-scope.md): the Backends in scope are in-memory, Redis and Postgres. Amends [1200](1200-the-roadmap-continues-past-m10-with-m11-the-milestone-that-measures-ostrel-on-aws.md): `docs/milestones/` lives until M12 is delivered. Amended by [1578](1578-the-postgres-backend-prepares-each-function-once-per-session-and-the-pooler-must-be-pgbouncer-1-21-or-later-with-prepared-statement-tracking.md): the adapter keeps no session state apart from one prepared statement for each function
- Date: 2026-12-23

## Context

[ADR 0001](0001-product-scope.md) (L4) put two Backends in scope, in-memory and Redis, and asked that the design allow Postgres later. The design has kept that promise from the start:

- [ADR 0009](0009-clustering-and-backend.md) (L79) sketches expiry for a Backend without native TTL as an indexed column claimed with `SKIP LOCKED`, and time from Postgres's `now()`.
- [ADR 0015](0015-deployment-and-binary.md) (L122) reserves the layout markers of `ostrel migrate` for Postgres.
- [§19.1](../spec/19-backend-abstraction.md) names one atomic, semantic transition per trait method, so no caller depends on how a Backend makes it atomic.
- The conformance suite ([§19.6](../spec/19-backend-abstraction.md)) is the contract of every adapter.

Redis gives no durability a failover keeps: asynchronous replication loses acknowledged writes ([§22.6](../spec/22-clustering-reapers.md)). An operator who already runs Postgres, and who wants a Backend whose writes survive a primary's loss when replication is synchronous, has no Backend today. The README promises Postgres on the roadmap.

## Decision

The roadmap continues past M11 with **M12, "Postgres Backend"**, decided by the maintainer on 2026-12-23. M12 adds a third adapter, `ostrel-backend-postgres`, with:

- full conformance parity: every test of the catalogue, no subset, run in six variants (plain on two Postgres majors, TLS, a least-privilege role, and two through PgBouncer);
- local benchmarks of it beside memory and Redis;
- an optional RDS for PostgreSQL in the bench environment of [M11](https://github.com/naharoo/ostrel/blob/76bd2d6a4/docs/milestones/M11.md);
- one branch (`wp/m12`) and one pull request for the whole milestone.

[`docs/milestones/M12.md`](https://github.com/naharoo/ostrel/blob/b6fb74620/docs/milestones/M12.md) is the plan, with every decision taken in the planning session. [§21a](../spec/21a-backend-postgres.md) is the Backend's normative section and [Appendix G](../spec/g-postgres-schema.md) its schema. §31 carries M12's scope and acceptance. M12's implementation ADRs start at 1301.

**This amends [0001](0001-product-scope.md) L4.** "Backends in scope now: in-memory and Redis only" becomes: in-memory, Redis and Postgres. NATS stays out of scope. [`docs/milestones/`](https://github.com/naharoo/ostrel/blob/012eb0985/docs/milestones/README.md) is deleted when the roadmap is delivered, as [0040](0040-delivery-workflow.md) says, and **the roadmap now ends with M12**, where [1200](1200-the-roadmap-continues-past-m10-with-m11-the-milestone-that-measures-ostrel-on-aws.md) ended it with M11.

The headline design choices, each with its reason. The tables of [M12.md](https://github.com/naharoo/ostrel/blob/b6fb74620/docs/milestones/M12.md) hold the rest.

- **One PL/pgSQL function per mutating trait method**, installed by `migrate`, called in one round trip, with `pg_notify` inside it. This is the Postgres counterpart of a Redis Lua script: the transition is atomic with its notification, and a notice is delivered at commit in commit order. A client-side transaction of several statements would pay a round trip for each and would hold row locks across the network.
- **READ COMMITTED with a written lock order, and `FOR UPDATE SKIP LOCKED` for queues.** A stronger isolation level would turn every conflict into a serialization failure that nodes then retry; a written order of locks (call row first) lets concurrent transitions wait for each other instead. A queue is read with `SKIP LOCKED`, so competing claimers pass over what another holds. A rollback by a serialization failure or a deadlock, which leaves nothing written, is `BackendError::NotExecuted`. The order itself is recorded by the ADR of the dispatch and claim stage.
- **Always safe behind a transaction pooler.** The adapter keeps no session state: `SET LOCAL` only, transaction-scoped advisory locks only, schema-qualified names. PgBouncer 1.21 or later in transaction mode, with prepared statements enabled, is the supported pooler. The one thing that needs a session is `LISTEN`, so notifications are **on by default and can be switched off**, with an optional direct URL for the listen connections alone. With them off the Backend says it publishes nothing and the nodes run on their polling fallbacks ([§22.4](../spec/22-clustering-reapers.md)). This needs a rule of the core, which the plan makes a stage of its own: a node never subscribes on a Backend whose capabilities say it publishes nothing.
- **PostgreSQL 15 or later, primary only.** 15 is the oldest major this milestone tests against; the adapter refuses an older server at start. Failover is by a multi-host URL that asks for a read-write session, and its data-loss window is documented the way Redis's is.
- **A schema for each deployment** (`backend.postgres.schema`), so a database can host several clusters and a conformance test can own a schema of its own.
- **`tokio-postgres` with rustls**, the TLS stack Redis uses, and `deadpool-postgres` for the pool if the licence policy admits it, else a small pool written by hand as the Redis adapter's is. No ORM and no query-builder crate: the functions are SQL the adapter embeds.
- **Always compiled in**, like Redis; the Backend is chosen by `backend.kind`.

## Consequences

Operators who run Postgres get a durable Backend with the semantics of the other two, proved by the same suite. The Backend port is exercised by a third, very different implementation, which is the reason the suite exists.

Costs follow. The conformance suite runs six more times, which CI splits into shards of its own so that the existing gate does not grow ([M12.md](https://github.com/naharoo/ostrel/blob/b6fb74620/docs/milestones/M12.md), the testing decisions). A Postgres Backend holds its logic in SQL, which no Rust compiler checks; the suite is the only guard. `native_expiry` is false on Postgres, which has no TTL, so the sweepers do all the cleanup. Polling-only operation is slower to notice a change than notifications are, at a poll cost the operations guide states.

A release of M12 needs nothing special of the repository: the pull request does not bump the version, and the maintainer runs `just release 0.3.0` after the merge.

## Alternatives considered

- **Client-side transactions of several statements.** Rejected: one round trip per transition is what keeps Postgres competitive, and a function keeps a transition's reads and writes in one place beside its notification.
- **SERIALIZABLE isolation.** Rejected: it would turn contention on hot rows into retries nodes pay for, where a written lock order and `SKIP LOCKED` make the contention wait or pass.
- **Reliance on session state a transaction pooler does not track (session `SET`, session advisory locks, `LISTEN` on the pooled connection) for speed.** Rejected: it makes the adapter unusable behind a transaction pooler; protocol-level prepared statements are allowed, because PgBouncer 1.21 or later tracks them when `max_prepared_statements` is above zero. A transaction pooler is how most managed Postgres is run at scale.
- **Notifications by polling alone.** Rejected as the only mode: `LISTEN`/`NOTIFY` is the fast path and works where the connection is direct. Polling is the fallback, chosen by an operator who cannot give the adapter a session.
- **sqlx or an ORM.** Rejected: nothing the adapter does is a query a type-checked builder would help with, and a macro that checks SQL needs a database at build time.
- **A table or schema layout shared by deployments.** Rejected: one schema for each deployment keeps a deployment's objects apart and its removal a single drop.
