# Appendix G — Postgres schema

[§21a](21a-backend-postgres.md) summarises the tables of the Postgres Backend. The authoritative list of tables, columns, indexes and functions lives with the adapter, in the embedded SQL that `migrate` runs, and its choices are recorded as ADRs of the stages that implement it [SD]. This appendix states what holds whatever the list is. It holds no DDL.

- **A schema for each deployment.** Every object lives in the schema named by `backend.postgres.schema` (default `ostrel`), and nothing the adapter creates lies outside it.
- **The layout version** lives in a meta table, written by `migrate`. A node refuses a schema that is not migrated, one older than its own layout and one newer ([§21a.3](21a-backend-postgres.md)).
- **Every expiring record carries `expires_at`** and is read lazily: a read treats a record whose time has passed as absent ([§19.1](19-backend-abstraction.md) rule 5), whatever the native expiry or the sweepers have done.
- **Expiry entries are claimed with `FOR UPDATE SKIP LOCKED`** from an indexed representation. A claim of [§19.4](19-backend-abstraction.md) takes a batch of due entries that no other claim holds, so that concurrent reapers never take the same entry. Whether the representation is an indexed column on the records or a table of its own is the implementing stage's ADR [SD].
- **Time is the database's.** Columns that hold a time hold microseconds of Backend time, which a function reads from `now()` ([§21a.2](21a-backend-postgres.md)); no function takes a time from a node, except under the `test-clock` feature, as [§21a.2](21a-backend-postgres.md) says.
- **Opaque blobs** (the policy snapshot, payloads, forwarded attributes, encrypted fields) are stored as `bytea` and never parsed by a function.
- **Indexes** serve the queue claim order of [§19.3](19-backend-abstraction.md), the expiry claim and the control plane's listings; a table the adapter claims from carries the index its claim reads.
- **Two counts of a group's attempts.** The count a group limit enforces joins the attempts to their calls and is exact; the count the `members` read reports reads the attempts alone, so an attempt whose call is gone counts until its lease lapses.
