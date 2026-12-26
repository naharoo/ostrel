# 1313. Contracts live in a sequence row, a contract row and a revision table; expiry entries live in one table

- Status: Accepted
- Date: 2026-12-24

## Context

The contracts of the Backend port share one change sequence, keep every revision with its descriptor set, and answer
`contracts(since)` with the latest state of each contract changed after a sequence. A deletion keeps the revision
numbers of the contract. The node lease is the first expiry entry the Backend writes, and the appendix of the
schema leaves open whether an expiry entry is a column of its record or a table of its own.

## Decision

- **The sequence** is the one row of `contract_seq`. A push and a deletion lock it `FOR UPDATE` first, so all
  writers of contracts take turns, and decide on the sequence they find after the lock, never on a read from before
  it (READ COMMITTED reads again after a wait). A sequence that is not the expected one is `seq_mismatch`.
- **A contract** is a row of `contracts`: its latest revision number, whether it is deleted, and the sequence of its
  last change, indexed, so `contracts(since)` is one indexed read in the order of the last change. The row outlives
  the contract's revisions, which keeps revision numbers from being handed out again.
- **A revision** is a row of `revisions` keyed by contract and number, with the descriptor set as `bytea`. A
  deletion removes the rows. A sweep of revisions numbers each contract's revisions from the latest, and deletes
  those beyond the retained count whose successor was pushed at least `revision_age` ago, oldest first, up to its
  batch.
- **An expiry entry** is a row of `expiry` keyed by kind and subject, with its due time, the claim that holds it and
  the end of the hold; its index serves the claim of due entries by kind. This is the representation the appendix
  asks for. The node lease writes `NodeLease` entries now; the stages that own the other kinds write theirs into
  the same table, and the stage that claims entries reads it.
- **Time** is `backend_now()`, which reads `now()`, the start of the transaction, so a function and every row it
  filters see one instant ([ADR 1315](1315-time-is-one-sql-function-whose-body-the-build-chooses-and-a-test-clock-sets-it-through-a-transaction-local-setting.md)), never a node's.
- **A node that leaves** makes its `NodeLease` entry due now and frees it of any claim, whenever the entry's due time or
  the end of a live hold lies ahead of now, as the memory and Redis adapters do (they bring the entry forward, which
  frees a held one, because a claim hides an entry by moving its time ahead). An entry that is due and unheld, or whose
  hold has lapsed, is already due and is left as it is. This is the entry a claim of the expiry stage holds, and that
  stage's `ack_expired` relies on a leave freeing it. Decided in the review of the fifth stage, which found the
  adapter keeping a claim on an entry that had come due.

## Consequences

Contract writes are serialised by one row, which is the sequence's own contract; reads are single statements. The
sweep numbers every revision of every contract on each run, which is acceptable for the count of contracts a
deployment has, and a later stage may bound it with an index if a deployment shows otherwise. `expiry` is shared, so
the stage that claims entries writes its functions against it and keeps its index.
