# 1419. A Postgres call is one message to open, one to run and one to commit, and reads made together share a transaction

- Status: Accepted
- Date: 2026-12-27

## Context

The M12 record found the Postgres adapter bound by CPU and round trips, not by fsync. Every Backend call sent four messages: the `BEGIN`, the `SET LOCAL statement_timeout`, the function call and the `COMMIT`, each awaited before the next. The post-wake read of a watch fan-out made it worse: every woken party read the call, or the result, in a transaction of its own, on a pool that may hold one connection.

## Decision

**A call is three messages.** One simple-query message opens the transaction at READ COMMITTED and sets `SET LOCAL statement_timeout` (and, under `test-clock`, the injected time); one extended-protocol message runs the function; one simple-query message commits. The guarantees are those of the four-message form: the isolation level is explicit, nothing outlives the transaction (`SET LOCAL` only), the silence bound of twice the command timeout applies to the whole call, and a failure is classified as before (`NotExecuted` for a read and for a failure before the call was sent, `Ambiguous` for a mutating call that was sent). A call that is cancelled or fails while its transaction is open rolls it back, and a connection that cannot be rolled back is dropped from the pool, never lent on.

**Reads made together share a transaction.** `call_status` and `result` go through a coalescer: the parties that wait while a batch runs are the next batch, and a batch reads every call in one transaction, the functions pipelined in one burst. Each party is answered the rows of its own call; a failure of the batch is every party's failure, with its class. A batch runs on a task of its own, so a party that gives up loses nothing for the others. Each function call is still its own statement, so each call is read from one consistent snapshot, and a call that moved on between two parties' wake-ups is shown as it stands when the batch ran: the parties read "once more", never an older state than the notice that woke them.

**The subscribe settle was already one query for every subscription that waits.** Subscriptions made while a settle runs are answered by the next one; a test pins six concurrent subscriptions to one `SELECT 1` on the listen connection. Letting notices flow to the hub during that query was considered and left: the notices before the answer arrive just before it either way.

## Consequences

A call costs two fewer waits. N concurrent status or result reads cost two framing messages, not 2N, and one pool checkout. The extended protocol still parses the function call on every call: named, cached statements would remain in the session, which the pooler-handoff guarantee forbids, so prepared top-level calls are deferred.

## Alternatives considered

Prepared, cached statements: they leave `pg_prepared_statements` entries in a session a pooler hands on. Relaxing that makes correctness depend on the pooler's version and settings; refused.

One SQL function that takes an array of ids: it would need a batch variant of each reading function with its own columns, for a saving the pipelined form already gives.
