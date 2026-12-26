# 1321. Results, streams, DEKs and audit in Postgres: a writer takes the call row first, a reader takes nothing, and the audit listing has its window

- Status: Accepted
- Date: 2026-12-24

## Context

The last groups of the port that need no notice are the result and the status of a call, the stream channels of a
streaming call, the wrapped DEKs and the audit log. The memory and Redis Backends are the witnesses; where they
disagree, the Decision says which the Postgres Backend follows. The lock order is that of
[ADR 1316](1316-locks-are-taken-in-one-written-order-and-a-claim-never-waits-for-a-call-row.md), the expiry entries
those of [ADR 1320](1320-expiry-claims-are-remembered-in-a-table-and-each-sweep-takes-its-rows-with-skip-locked.md).

## Decision

**Results.** `call_result` answers a completed call's outcome and response, and for a Broadcast the decided result of
each branch ordered by the position the dispatch gave it and then by the bytes of its name; `call_branch_results`
answers the branches as they stand, but for those the reader names, in the same order. Each is one `STABLE` statement,
so one snapshot, and a call past its `expires_at`, one that has not completed and one whose result was dropped by the
sweep of results have none. The call status is the projection of the record (`CallStatus::of_record`), as the memory
Backend reads it: the Redis Backend projects a few fields in a script, which here would repeat what the record read
already does. The admission still stores the timeout and the encryption of a call beside its record, as the Redis
Backend keeps those facts (the memory Backend keeps neither: it derives the encryption of a call from the record),
and the status does not read them, so they are kept and never read; the two columns are `NOT NULL`, and the
conformance factory for the test that clears them does nothing, because forgetting facts that nothing reads is
unobservable, where the memory factory does nothing because its Backend keeps no such facts. A status costs the read of the whole
record, which the memory Backend pays as well.

**Streams.** A channel is a row of `streams` (the grant, the last seq, the bytes appended, whether it is closed and
the last entry whole) and the entries a reader has not read past are rows of `stream_items`; the end marker is an entry
without a payload. `stream_grant` and `stream_append` take the call row `FOR UPDATE`, as a completion does, so an append
that waited for a completion finds the call ended and is answered `Closed`, and two appends of one seq are decided one
after the other on what the first left, never both. After the call row they lock the channel row (class 9 of the lock
order), and an append moves the `StreamIdle` entry of a claimed call with the holder cleared, as every writer of an
entry does. `stream_read` and `stream_status` take no call row. A read trims what it has read past, which no writer of
the channel depends on: it locks the entries it trims in the order of their seq and passes an entry another transaction
holds, which the next read trims. A state is one statement. `sweep_streams` takes the channel rows `SKIP LOCKED`, then
the entries of those channels, waiting for an entry a read holds (the order in which it meets them decides
nothing: the only other deleter of an entry is the read, which passes what it meets), deletes the entries and then the channels of up to a batch of calls that are gone, expired or ended a minute ago, in
the order of their ids in bytes, and answers the channels it deleted. An entry is a duplicate when it equals the last
entry taken whole, payload and charge included; the Redis Backend compares the payload and not the charge, so it
answers `Duplicate` where memory and Postgres answer `SeqConflict` for the same payload charged other bytes, which no
catalogue test separates. A seq, grant or charge above what a `bigint` holds is `Invalid`. The Redis Backend checks a
seq and a grant against what a script holds and passes a charge on unchecked into a floating-point number, so for a
charge the refusal here is stricter than the Redis Backend's and not aligned with it; it stays. A read of an unknown
call from seq 0 is `Invalid` in every Backend, with the detail of the argument from the Postgres and Redis Backends,
which look at it first, and with the detail of the unknown call from the memory Backend. The streaming calls of a node
are found by the caller's node and by the node of an attempt that has not ended, over two partial indexes.

**DEKs.** `put_dek` inserts, and on a conflict replaces the row only if the stored DEK has expired, so of two puts of
one id the one that reaches the row second finds the first committed and changes nothing; a DEK whose expiry is not
after Backend time is `Invalid`. A DEK is absent from `get_dek` from its expiry on, whether or not it was swept, and
`sweep_deks` deletes up to a batch of the expired ones, the oldest first and those that expired together in the order
of their ids in bytes, taking the rows `SKIP LOCKED`: Postgres has no native expiry, where the Redis Backend lets the
server expire the key and the memory Backend drops it on the next put.

**Audit.** `audit` is a table with an identity sequence, the Backend millisecond of the append, the time and action the
event carries and the event as an opaque blob. The order of the sequence is the order of the appends. An append deletes
from the front the events whose retention ended, up to the first that is kept and no more than the scan budget — a
bounded sliver, as the Redis witness bounds its trim, so a large expired backlog never holds an append past its
command timeout and the batched sweep remains the backstop — then appends, stamping the event never before the last
event's millisecond, so `appended_ms` follows the sequence even when the database clock steps back and the listing's
floor, which assumes that order, skips nothing still inside its window (the clamp the Redis witness puts on its ids). A listing reads newest
first, from the sequence a cursor (`audit:<seq>`, a sequence the database holds and never a negative one) names, among
the entries appended no earlier than the oldest millisecond an event it could return was appended in, and looks at no
more than the scan budget of them; it hands out the sequence of the last event of the page when another matches, else
that of the last entry it looked at when the budget ran out. The oldest such entry is found by the index on
`(appended_ms, seq)`, so a listing never reads the entries before it; the window that leaves is a row of the register
of deferred work. `sweep_audit` deletes from the front up to its batch, stopping at the first event that is kept. The
events an append or a sweep deletes are locked in the order of their seq and an event another transaction holds is
passed (`SKIP LOCKED`), so concurrent appenders and sweeps never wait for one another; two appends that race are
ordered by their sequence numbers, which the contract of the port leaves unordered.

**Lock order.** No lock class is added. `stream_grant` and `stream_append` join the functions that take a call row in
class 7, `stream_read`, `stream_status`, `call_result`, `call_branch_results`, `get_dek` and `audit_page` take none,
and `put_dek`, `sweep_deks`, `sweep_streams`, `append_audit` and `sweep_audit` take only rows of class 9. The rows of
class 9 that two writers can meet on are these, each with what the writer does when it meets one held:

- an audit event: `append_audit` and `sweep_audit` take events in the order of their seq and pass a held one;
- a stream entry: `stream_read` takes entries in the order of their seq and passes a held one, `sweep_streams` waits
  for a held one, in no order that matters, and `stream_append` only inserts entries,
  which no other transaction holds yet;
- a channel row: `stream_append` and `stream_grant` wait for it after the call row, `sweep_streams` passes a held
  one;
- a DEK row: `sweep_deks` passes a held one, and `put_dek` waits for one an uncommitted put or a sweep holds.

No cycle forms. The writers that pass what they meet wait for nothing, so they are never part of one. The only
writers that wait are `stream_append`, for a channel row that only a sweep holds, `stream_grant`, for a channel row
a sweep holds (its `ON CONFLICT DO UPDATE` meets it at the expiry boundary under clock skew), `sweep_streams`, for
entries that only a read holds, and `put_dek`, for the uncommitted put of the same DEK and for a DEK row that
`sweep_deks` holds. A sweep holds no call row and waits for
nothing but entries, a read waits for nothing, and a put holds no other lock, so a chain of waits ends at a writer
that is not waiting. No function that holds a class 9 row waits for a call row.

## Consequences

Every read of a result, a status, a channel and a DEK is one round trip and waits for no writer. A status costs the
read of the whole record. The channel of a call whose id was admitted again after the call expired is not taken by the
sweep while the new call lives, because the sweep finds a live call for it; the new call inherits the channel's last
seq and whether it is closed, as the memory Backend lets it, and the Redis channels of such a call are deleted with the
call's hash only in part. No test depends on either.
