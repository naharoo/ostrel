# 0052. Contracts, nodes and membership in the Backend

- Status: Accepted
- Date: 2026-12-03

## Context

[§19.3](../spec/19-backend-abstraction.md) gives the meta, contract, node and membership methods of the `Backend` port as signatures with one-line comments; [§9.3–§9.4](../spec/09-registry.md), [§18.2–§18.5](../spec/18-responders.md) and [§22.1–§22.4](../spec/22-clustering-reapers.md) describe how the registry, responders and nodes use them. The [conformance catalogue](../spec/f-conformance-catalogue.md) names F2–F16 only by title. Several behaviours both adapters must share are left open: ordering, idempotent replays across a moved sequence, deletion, invalid arguments, re-registration, initial credits and how the suite waits for notifications.

## Decision

**Contracts.**

- `put_revision` compares the content hash with the latest revision's **before** checking `expect_seq`: content equal to the latest revision is `Unchanged { revision }` even at a stale sequence, so a push retried after an ambiguous failure is idempotent rather than a `SeqMismatch`. Only the latest revision counts; content equal to an older revision is written as a new revision. `expect_seq` is compared with the global sequence, so any write to any contract makes it stale; a sequence ahead of the Backend's is a mismatch too.
- `delete_contract` removes every revision of the contract and advances the sequence, returning `Written { seq, revision }` with the revision that was latest. A contract already deleted is `Unchanged { revision }` (again before the sequence check, so a replay is idempotent); a contract that never had a revision is `BackendError::Invalid`.
- A deleted contract keeps its last revision number: pushing it again continues at the next number, so a revision number is never reused for other content that a call might have snapshotted.
- `contracts(since)` returns the latest state of every contract whose last change is after `since`, ordered by that change: `Latest(revision)` or `Deleted(package)`. A `since` ahead of the Backend's sequence means the Backend lost changes the caller saw (for example after a Redis failover), so it returns every contract, as for `since = 0`, rather than nothing.
- `revisions` lists the stored revisions oldest first. Every write and deletion that advances the sequence publishes `ContractsChanged { seq }` on `contracts`; unchanged and mismatched writes publish nothing.

**Nodes.**

- `node_heartbeat` upserts the node and its `NodeLease` entry at `now + ttl`; `nodes()` lists live nodes by node id. A node whose lease ends now is absent.
- `node_leave` removes the node and brings its `NodeLease` entry forward to now, so the `NodeLease` reaper interrupts the node's streams at once instead of after its ttl. Leaving an unknown node changes nothing.

**Leases and ttls.** A ttl that is zero, not a whole number of microseconds, or ends beyond the `Ts` range is `BackendError::Invalid` for node heartbeats, registration leases and claims of expired entries. A ttl is never rounded.

**Membership.**

- A registration's lease starts at `register` and is restarted by `register` and `renew` (`now + lease_ttl`). Every read treats a registration whose lease has ended as absent, without a sweep; `renew` never revives it.
- A new registration advertises its whole capacity until its first renewal, as nothing is in flight for it yet; advertising 0 would make group selection report a spurious `OVERLOADED` right after a responder registers.
- Registering a live `reg_id` again re-binds it to the new Session and node, takes the new capacity, labels and lease ttl, and keeps its advertised credits. Its group and ops cannot change: a different group or op list is `BackendError::Conflict`, since the same `reg_id` must mean the same registration. Once its lease has ended, the `reg_id` registers as new with any definition.
- `register` rejects a registration without ops or listing an op twice (`Invalid`).
- `renew` returns `Gone` for a registration that is unknown, expired, deregistered or bound to another Session, so a Session that lost its registration to a resumed one cannot renew it.
- `members(op)` returns one `GroupInfo` per group with live registrations, ordered by group name, summing their last advertised credits.
- `registrations(filter, page)` lists live registrations by `reg_id`; a page's cursor is the `reg_id` of its last item, and a cursor the Backend did not hand out is `Invalid`.
- `register` publishes `MembershipChanged { op }` for each of its ops; `deregister` does the same when it removed a live registration, and nothing otherwise.

**Contract value types.** This amends [ADR 0046](0046-backend-port-types.md)'s signature changes:

- `Seq` is a newtype over `u64` instead of a `u64` alias: `Seq::ZERO` before the first change, `next()` advances it and fails with `SeqError::Exhausted` instead of wrapping. Any `u64` is a sequence (`From<u64>`), as adapters read it back from their own records.
- A revision number is `RevisionNumber`, a newtype over `NonZeroU32` instead of `u32`: `RevisionNumber::FIRST` is 1, `TryFrom<u32>` rejects 0 (`RevisionNumberError::Zero`), and `next()` fails with `Exhausted` instead of wrapping. It is the type of `PutRevision`'s revisions, `RevisionMeta::revision`, `Invocation::revision` and the `rev` argument of `Backend::revision`, so asking for revision 0 is unrepresentable.
- `RevisionWrite::content_hash` and `RevisionMeta::content_hash` are `ostrel_proto::canonical_descriptor_set::ContentHash` instead of `String`, so only a well-formed hash reaches the Backend.
- A Backend that cannot advance the sequence or a contract's revision number fails the write with `BackendError::Internal` and changes nothing.

**Meta.** `migrate(to)` writes the layout version; layouts start at 1, so `migrate(0)` is `Invalid`. The in-memory Backend supports layout 1 only.

**Notifications in the in-memory Backend.** Each subscription has its own bounded inbox (1024 events) that drops its oldest event when full; publishing delivers to every open subscription of the channel inside the transition. This replaces the `tokio::sync::broadcast` per channel family that [§20](../spec/20-backend-memory.md) used to name, by the maintainer's decision: it keeps the same lossy, per-subscriber behaviour without a runtime dependency in the adapter, and [§20](../spec/20-backend-memory.md) now describes that behaviour instead of the mechanism. A subscription without channels is `Invalid`.

**Expiry in the in-memory Backend.** `claim_expired` is implemented for every kind now, because F9 claims `NodeLease` entries: it returns up to `batch` due entries earliest first and hides each until `now + claim_ttl`. A batch of 0 is `Invalid`.

**Conformance harness.** This amends [ADR 0050](0050-conformance-harness-and-fault-injection.md):

- `run_conformance!(factory; f1_…, f2_…)` expands to the named tests only; `run_conformance!(factory)` still expands to the whole catalogue. The harness's own test runs F1 against its recording Backend, which cannot pass the rest.
- The suite waits up to 5 s of real time for a notification (`ConformanceError::NoEvent`), since a Backend may publish after the transition returns. For that and for racing calls (`tokio::join!`), the `conformance` feature now enables an optional `tokio` dependency with `time` and `macros`; product builds are unaffected.
- Catalogue codes F106–F114 specify the behaviours above that F2–F16 do not cover.
- Conformance tests assert the `BackendError` variant of a rejection (`Invalid`, `Conflict`) but not its `detail`, which each adapter words itself; each adapter's own unit tests assert its exact details.

## Consequences

- Both adapters share one reading of every contract, node and membership method; the Redis scripts must check content before sequence in `put_revision` and `delete_contract`, keep a deleted contract's last revision number, and bring the `NodeLease` entry forward in `node_leave`.
- A registry that pushes after a Backend lost data receives the full contract state and reloads it.
- The conformance suite depends on `tokio` when its feature is on; every adapter already runs it on `tokio`.

## Alternatives considered

- **Checking `expect_seq` first in `put_revision`**: rejected; a retried push would fail with `SeqMismatch` after its own write succeeded.
- **Restarting revision numbers at 1 after deletion**: rejected; a call that outlived the deletion could resolve its snapshotted revision number to different content.
- **Advertising 0 credits until the first renewal**: rejected; it reports spurious `OVERLOADED` for up to one heartbeat interval.
- **Replacing a live registration's group or ops on re-registration**: rejected; it silently moves in-flight claims' registration to another group, and resume always carries the original definition.
