# 1419. A Postgres call is one message to open, one to run and one to commit, and reads made together share a transaction

- Status: Accepted
- Date: 2026-12-27

## Context

The M12 record found the Postgres adapter bound by CPU and round trips, not by fsync. Every Backend call sent four messages: the `BEGIN`, the `SET LOCAL statement_timeout`, the function call and the `COMMIT`, each awaited before the next. The post-wake read of a watch fan-out made it worse: every woken party read the call, or the result, in a transaction of its own, on a pool that may hold one connection.

## Decision

**A call is three messages.** One simple-query message opens the transaction at READ COMMITTED and sets `SET LOCAL statement_timeout` (and, under `test-clock`, the injected time); one extended-protocol message runs the function; one simple-query message commits. Each is awaited before the next is sent, so a call waits for three answers, not four. The guarantees are those of the four-message form: the isolation level is explicit, nothing outlives the transaction (`SET LOCAL` only), and a failure is classified as before (`NotExecuted` for a read and for a failure before the call was sent, `Ambiguous` for a mutating call that was sent).

**The silence bound covers the whole call.** The call, a failed call's `ROLLBACK` included, runs inside one bound: twice the command timeout, and for a batch of reads that of a batch of that many statements (the command timeout for each, and one more). A batch holds at most 32 reads, so its bound is at most 33 command timeouts, against the two of one call, and every read of the batch waits out the one bound; the spec's retry budget says so. A call that fails answers its error as soon as the rollback is done; one whose rollback is not answered by the bound drops its connection and still answers the failure it follows, so that a call the server refused before it wrote stays `NotExecuted`; one that outlives the bound answers `unanswered` and drops its connection.

**A cancelled call drops its connection.** A call whose future is dropped while its transaction is open, by its caller or by the silence bound, does not roll back: the connection is closed and the server rolls the transaction back. A failed call rolls back and keeps the connection when the `ROLLBACK` succeeds. The cost is that a burst of cancellations is a burst of reconnects, which the pool absorbs as churn; nothing leaks, since a dropped connection leaves the pool and is reopened on demand.

**Reads made together share a transaction.** `call_status` and `result` go through a coalescer: the parties that wait while a batch runs are the next batch, at most 32 to a batch, and a batch reads every call in one transaction, the functions pipelined in one burst. Each party is answered the rows of its own call, and a record that cannot be decoded fails its own party only. A failure of the transaction is every party's failure, with its class and its cause: the crate's own errors are copied whole, so they still downcast, and any other cause keeps its message and its chain. A batch runs on a task of its own, so a party that gives up loses nothing for the others, and the steps that join a party and end a run are one step under one lock, so a party that arrives as a run ends starts the next. Each function call is still its own statement, so each call is read from one consistent snapshot, and a call that moved on between two parties' wake-ups is shown as it stands when the batch ran: the parties read "once more", never an older state than the notice that woke them.

**The subscribe settle was already one query for every subscription that waits.** Subscriptions made while a settle runs are answered by the next one; a test pins six concurrent subscriptions to one `SELECT 1` on the listen connection. Letting notices flow to the hub during that query was considered and left: the notices before the answer arrive just before it either way.

## Consequences

A call costs two fewer waits. N concurrent status or result reads cost two framing messages, not 2N, and one pool checkout. The extended protocol still parses the function call on every call: named, cached statements would remain in the session, which the pooler-handoff guarantee forbids, so prepared top-level calls are deferred.

## Alternatives considered

Prepared, cached statements: they leave `pg_prepared_statements` entries in a session a pooler hands on. Relaxing that makes correctness depend on the pooler's version and settings; refused.

One SQL function that takes an array of ids: it would need a batch variant of each reading function with its own columns, for a saving the pipelined form already gives.
