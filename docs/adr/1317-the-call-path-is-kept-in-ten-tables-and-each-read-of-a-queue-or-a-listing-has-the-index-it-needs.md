# 1317. The call path is kept in ten tables, and each read of a queue or a listing has the index it needs

- Status: Accepted
- Date: 2026-12-24

## Context

The stage of admission, dispatch and claim stores a call, its branches and attempts, the queues the attempts wait in,
the quotas that admit it, and the answers that make a repeated send harmless. The appendix on the schema asks that a
table the adapter claims from carry the index its claim reads, and that the stage record what it stores. The fifth
stage did so for contracts, membership and expiry entries (1313, 1314).

## Decision

Ten tables, each created with `IF NOT EXISTS` by `migrate`, in the one schema of the deployment:

- **`calls`**: one row for each call, keyed by call id. The call's record as admitted is the `init` blob, never
  parsed by a function; the facts a function decides on are columns of their own (op, state, deadline, the dispatch
  grace, the timers of its policy, the group limits as a default and two parallel arrays, the dedup name and
  window, the Collect Policy text of a Broadcast, the preference of the last dispatch, the end of a wait, `expires_at`).
  A call whose `expires_at` has passed is absent to every read and a call id admitted again replaces it whole
  (`purge_call`: the call row, then the invocations, then the timer entries, then the rows of its attempts,
  dispatched attempts and branches, so the list of timer kinds in that function, `StopGrace` among them, is the
  list of kinds a call can leave). Indexes: the primary key; `calls_by_op`
  on the op of the calls that have not completed, for the check that a contract is in use; and `calls_by_id_bytes`
  on the call id in byte order, which the listing reads (the primary key is in the default collation, which
  does not give the byte order the cursor of the listing names).
- **`call_branches`**: one row for each branch (the unicast call's one branch has the empty name), with its state,
  current attempt, retries, redeliveries, the group it is queued in, the groups it was passed over by, and the
  `position` the dispatch gave it, so a record lists the branches of a Broadcast in the order the dispatch named
  their groups and not in the collation order of their names.
- **`dispatched_attempts`**: one row for each attempt that was dispatched, claimed or not, with the span id of its
  dispatch and when it was queued; the attempt row of a claim copies the span id from it.
- **`invocations`**: the queues. One row for each queued attempt: its op, its queue group (the group's own, or `*` for
  the unassigned queue), the call, branch and attempt, the enqueue time, the queue expiry, the session it avoids,
  the groups that may claim it and its preference. Index `invocations_queue (op, grp, enqueued_at, inv_id)` is what
  a claim reads: one queue, oldest first, from a position. A claim reads each queue in windows of 64 rows with
  a `LIMIT` and a position compared against a sentinel when it has none, because the planner can use the position
  as an index condition only then and, with a `LIMIT`, orders from the index whatever it expects the loop to read.
  `invocations_by_call (call_id)` serves the purge of a call and the stale check.
- **`attempts`**: one row for each claimed attempt, with the registration, session and node that took it, its labels,
  its lease and when it ended. Index `attempts_running (op, grp)` where it has not ended, which the group limit counts.
- **`claims`**: one row for each claim id, the request it was made as, and the invocations it answered, kept for the
  replay window so that a claim sent again is answered as the first was. A row past its window is read as absent
  and is not yet removed: the sweep of the stage that adds sweepers prunes it (a row of the deferred list).
- **`dedup_records`** (by dedup name, carrying the request hash, the state and the window), **`admit_answers`** (by
  the id of a call that attached to a Dedup Record or conflicted with one, so a repeat of the admission is answered
  as the first send was), **`quota_rates`** (the theoretical arrival time of a rate key) and **`quota_slots`** (the
  calls that hold a slot of a concurrency key, which a read prunes when its call no longer holds one).

Both the claim's read and the listing's read are pinned by a plan test that takes the query from the shipped SQL and
asks the server for its plan without knowing the parameters, as a function plans it: Limit over an index scan of
`invocations_queue` with the position in its index condition, and Limit over an index scan of `calls_by_id_bytes`
with the cursor in its index condition, neither with a sort or a sequential scan. Before the change the first was a
sort of the op's whole queue over a sequential scan and the second a sort of every live call.

## Consequences

A claim passes over at most the pass bound of entries of each queue of each op, so it reads at most a few hundred
index entries however long a backlog is. Each admission writes one extra index entry for the byte-order index of
calls. A new timer kind a call can leave must be added to `purge_call`; a new column of `calls` must be reset by
the plain insert, which is why an admission after an expiry deletes the row instead of updating it.
