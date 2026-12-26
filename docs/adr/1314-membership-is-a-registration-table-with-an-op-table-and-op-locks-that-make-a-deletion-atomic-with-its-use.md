# 1314. Membership is a registration table and an op table, and op locks make a contract's deletion atomic with its use

- Status: Accepted
- Date: 2026-12-24

## Context

A contract may be deleted only while none of its ops is in use, and the check and the deletion are one step: a
registration or a call admitted while the deletion runs is seen by the check or comes after the deletion. Postgres
reads committed data only, so a registration that commits between the check and the write is invisible to both.

## Decision

- **Registrations** are rows of `registrations` keyed by registration id with the lease end (`expires_at`, indexed
  for the sweep), the credits advertised, and the credits claimed since the last renewal, which a renewal resets.
  The ops a registration serves are also rows of `registration_ops` keyed by op, so the live members of an op are an
  indexed read and a listing by op or group joins them.
- **Op locks** are transaction-scoped advisory locks keyed by a hash of the schema and the op. A registration takes
  the shared lock of each op it serves, a deletion takes the exclusive lock of each op it names, and both take them
  in the order of the hash. A deletion holds the sequence row before its op locks, a registration holds its own id
  lock before its op locks, so no cycle can form. A registration that waits for a deletion registers after it; a
  deletion that waits for a registration sees it. The admission of a call has to take the shared lock of its op for the
  check to see it; the dispatch stage's lock order records where.
- **A deletion judges only rows it holds.** After its op locks it locks the registration rows of its ops in id order
  and only then reads whether any is live, so a renewal that was waiting for a row when the deletion came lands
  first and the deletion sees its lease; a deletion that is decided removes the registrations of its ops whose leases
  lapsed, so a renewal that waits behind it finds nothing to extend. A renewal takes no op lock and reads the time
  before it waits, which is why the deletion, not the renewal, carries this: a live lease of a deleted contract's op
  is what the order exists to prevent. Added in the review of the fifth stage.
- A registration is locked by an advisory lock on its id, taken first, so two registrations of one id never
  insert at once; a deregistration takes the same lock. A renewal locks the rows it renews in id order.
- **The sampler lease** is the one row of `sampler`, granted by one `INSERT … ON CONFLICT DO UPDATE … WHERE` that
  succeeds for a free, lapsed or own lease, so a rival that waits for an uncommitted grant is told its holder.
- **Cluster counts** are one `STABLE` SQL statement, which reads one snapshot of the whole answer. The registrations
  and credits are counted now; the calls in flight and the queue depths join the same statement when calls and
  queues exist.
- **Events** of a membership or contracts change go through `publish_event(channel, payload)`, called inside the
  function that makes the change. It publishes nothing until the notifications stage gives it a body, so the
  functions that make the changes are not touched again.

## Consequences

The lock order of the dispatch stage extends this one: sequence row, then op locks in hash order, then call rows,
then queues. Op locks are shared across deployments of one database only by hash collision, which costs a wait and
never a wrong answer. `group_running_attempts` returns zero until attempts exist; the dispatch stage replaces it.
