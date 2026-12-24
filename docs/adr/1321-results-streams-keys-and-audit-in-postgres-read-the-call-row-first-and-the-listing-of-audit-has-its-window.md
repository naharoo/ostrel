# 1321. Results, streams, keys and audit in Postgres: a writer takes the call row first, a reader takes nothing, and the audit listing has its window

- Status: Accepted
- Date: 2026-12-24

## Context

The last groups of the port that need no notice are the result and the status of a call, the stream channels of a
streaming call, the wrapped keys and the audit log. The memory and Redis Backends are the witnesses; where they
disagree, the Decision says which the Postgres Backend follows. The lock order is that of
[ADR 1316](1316-locks-are-taken-in-one-written-order-and-a-claim-never-waits-for-a-call-row.md), the expiry entries
those of [ADR 1320](1320-expiry-claims-are-remembered-in-a-table-and-each-sweep-takes-its-rows-with-skip-locked.md).

## Decision

**Results.** `call_result` answers a completed call's outcome and response, and for a Broadcast the decided result of
each branch ordered by the position the dispatch gave it; `call_branch_results` answers the branches as they stand,
but for those the reader names. Each is one `STABLE` statement, so one snapshot, and a call past its `expires_at`, one
that has not completed and one whose result was dropped by the sweep of results have none. The call status is the
projection of the record (`CallStatus::of_record`), as the memory Backend reads it: the Redis Backend projects a few
fields in a script, which here would repeat what the record read already does. The admission still stores the timeout
and the encryption of a call beside its record, and `forget_status_facts` (a test-clock function) clears them, which is
why those two columns of `calls` are nullable; the status does not read them, and the register of deferred work records
that a status loads the whole record.

**Streams.** A channel is a row of `streams` (the grant, the last seq, the bytes appended, whether it is closed and
the last entry whole) and the entries a reader has not read past are rows of `stream_items`; the end marker is an entry
without a payload. `stream_grant` and `stream_append` take the call row `FOR UPDATE`, as a completion does, so an append
that waited for a completion finds the call ended and is answered `Closed`, and two appends of one seq are decided one
after the other on what the first left, never both. After the call row they lock the channel row (class 9 of the lock
order), and an append moves the `StreamIdle` entry of a claimed call with the holder cleared, as every writer of an
entry does. `stream_read` and `stream_status` take no lock: a read trims what it has read past, which no writer of the
channel depends on, and a state is one statement. `sweep_streams` takes the channel rows `SKIP LOCKED`, deletes the
entries and then the channels of up to a batch of calls that are gone, expired or ended a minute ago, in the order of
their ids in bytes, and answers the channels it deleted. An entry is a duplicate when it equals the last entry taken
whole, payload and charge included; the Redis Backend compares the payload and not the charge, so it answers
`Duplicate` where memory and Postgres answer `SeqConflict` for the same payload charged other bytes, which no
catalogue test separates. A seq, grant or charge above what a `bigint` holds is `Invalid`, as the Redis Backend refuses
those above what a script holds. The streaming calls of a node are found by the caller's node and by the node of an
attempt that has not ended, over two partial indexes.

**Keys.** `put_dek` inserts, and on a conflict replaces the row only if the stored key has expired, so of two puts of
one id the one that reaches the row second finds the first committed and changes nothing; a key whose expiry is not
after Backend time is `Invalid`. A key is absent from `get_dek` from its expiry on, whether or not it was swept, and
`sweep_deks` deletes up to a batch of the expired ones, the oldest first, taking the rows `SKIP LOCKED`: Postgres has no
native expiry, where the Redis Backend lets the server expire the key and the memory Backend drops it on the next put.

**Audit.** `audit` is a table with an identity sequence, the Backend millisecond of the append, the time and action the
event carries and the event as an opaque blob. The order of the sequence is the order of the appends. An append deletes
from the front the events whose retention ended, up to the first that is kept, then appends. A listing reads newest
first, from the sequence a cursor (`audit:<seq>`) names, among the entries appended no earlier than the oldest
millisecond an event it could return was appended in, and looks at no more than the scan budget of them; it hands out
the sequence of the last event of the page when another matches, else that of the last entry it looked at when the
budget ran out. The oldest such entry is found by the index on `(appended_ms, seq)`, so a listing never reads the
entries before it. `sweep_audit` deletes from the front up to its batch, stopping at the first event that is kept.
Concurrent appenders take no lock: two appends that race are ordered by their sequence numbers, which the contract of
the port leaves unordered.

**Lock order.** No lock class is added. `stream_grant` and `stream_append` join the functions that take a call row in
class 7, `stream_read`, `stream_status`, `call_result`, `call_branch_results`, `get_dek` and `audit_page` take none,
and `put_dek`, `sweep_deks`, `sweep_streams`, `append_audit` and `sweep_audit` take only rows of class 9 (the sweeps
`SKIP LOCKED`, never waiting). No function that holds a class 9 row waits for a call row.

## Consequences

Every read of a result, a status, a channel and a key is one round trip and waits for no writer. A status costs the
read of the whole record, which the register of deferred work records. The channel of a call whose id was admitted
again after the call expired stays until the sweep takes it; the Redis channels of such a call are deleted with the
call's hash only in part, and no test depends on either.
