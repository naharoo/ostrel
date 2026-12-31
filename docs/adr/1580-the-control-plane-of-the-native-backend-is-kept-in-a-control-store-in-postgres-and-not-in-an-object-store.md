# 1580. The control plane of the native Backend is kept in a Control Store in Postgres and not in an object store

- Status: Accepted. Amends [1600](1600-the-roadmap-continues-past-m14-with-m15-the-native-backend.md): where it keeps the durability of the control plane in an object store
- Date: 2026-12-30

## Context

[ADR 1600](1600-the-roadmap-continues-past-m14-with-m15-the-native-backend.md) settled, as the starting point WP0 measures, that the control plane of the native Backend (contracts, data keys, audit and the cluster identity) survives a stop of every node through an object store: snapshots on every change with a pointer to the last one, audit shipped in bounded batches, and an identity marker beside them. The maintainer revisited that on 2026-12-30. An object store has no transaction, so the snapshot, the pointer and the marker needed machinery to stay consistent, and the audit window was minutes. Postgres is already a Backend of Ostrel, its operation is documented, and its pooler requirement is settled by [ADR 1578](1578-the-postgres-backend-prepares-each-function-once-per-session-and-the-pooler-must-be-pgbouncer-1-21-or-later-with-prepared-statement-tracking.md).

## Decision

- **The control plane is kept in a Control Store, in Postgres.** The Control Store is behind a trait inside the native Backend's crate, as the `Clock` and the `KeyProvider` are ports: the Postgres implementation is an adapter module of that crate, the composition root wires it, and a later implementation swaps in behind the trait. It is not a crate of its own and shares no plumbing with the Postgres Backend.
- **Every write is one transaction that keeps no session state**, correct behind PgBouncer in transaction mode. Prepared statements are allowed under ADR 1578's requirement.
- **There is no `LISTEN` and no `NOTIFY` anywhere in the Control Store.** A change of the control plane reaches the other nodes through the native Backend's own replication; Postgres is durability only.
- **The snapshots and the pointer to the last one are gone.** Contracts, keys and the identity are written transactionally when they change. The cluster identity is a row under a unique constraint: nodes form a cluster only when the Control Store holds no such row, the race of nodes that start together is decided by the constraint inside a transaction, and forming fresh despite a row is a guarded transaction the operator asks for.
- **Audit is written asynchronously in small, near-real-time batches**, so a total stop loses about one flush interval of audit, down from minutes.
- **Control-plane writes fail while Postgres does not answer**, which is acceptable because contract and key writes are rare. Audit is held in a bounded buffer, and the policy for its overflow is stated and never silent; the size and the policy are closed by an ADR of the package that builds the Control Store.

## Consequences

The native Backend's deployment is nodes and Postgres (and PgBouncer). The pitch that it needs no database is given up, and the plan says so. The object store, its snapshot machinery and its pointer leave the plan, the bootstrap race becomes transactional, and the audit window shrinks. The cost is a new dependency of the native Backend's crate, to be approved when the package starts, and an operator who must run Postgres for a cluster that holds no call data in it.

## Alternatives considered

- **The object store of ADR 1600.** Rejected: no transactions, so a snapshot, its pointer and the identity marker need machinery that Postgres gives for free, and the audit window is minutes.
- **A separate crate for the Control Store.** Rejected: a port inside the native Backend's crate is the pattern of the clock and the key provider, and a separate crate adds a seam nothing needs.
- **Change propagation by `LISTEN` and `NOTIFY`.** Rejected: the native Backend's replication already carries it, and a second channel through a pooler in transaction mode is state a session cannot keep.
