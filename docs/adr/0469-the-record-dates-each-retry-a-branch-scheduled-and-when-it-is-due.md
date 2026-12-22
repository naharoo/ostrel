# 0469. The record dates each retry a branch scheduled and when it is due

- Status: Accepted. Amends [0445](0445-the-retry-scheduled-and-redelivered-events-wait-for-a-dated-record-of-them.md). Amended by [0480](0480-a-broadcasts-first-branch-lists-the-retries-it-scheduled-before-its-branches-existed.md)
- Date: 2026-12-15

## Context

[0445](0445-the-retry-scheduled-and-redelivered-events-wait-for-a-dated-record-of-them.md) left the `retry_scheduled{delay}` span event out: the record counts the retries of a branch but neither dates
them nor keeps the backoff. The delay is a decision of the core's retry policy, stored today only as a timer.

## Decision

- `BranchRecord.scheduled_retries` lists, in the order they were scheduled, `{attempt, scheduled_at, due_at}`: the
  number of the attempt the retry will make, the Backend time of the transition that scheduled it, and when it is
  due. The delay is `due_at - scheduled_at`; the Backend computes none, it stores what the transition was told.
- Every transition that backs a branch off writes it in the same step: a result with a retry, a lost lease, an
  attempt timeout stopped for a retry (`scheduled_at` is the time the attempt was stopped), a queue expiry and a
  wait expiry no responder claimed. A replay writes none.
- Memory keeps the list on the branch. Redis appends to the call hash field `br:{branch}:retry_log` (a JSON list
  of digit strings, for the same reason attempt JSON keeps its times as digits) and the `call` reply ends each
  branch row with the list. The layout version does not move (additive, nothing released).
- A retry is dated by the transition's time, not by the end of the attempt: the two are the same instant for a
  result and a lost lease, and the transition's time is all a retry of an attempt that never ran has.

## Consequences

- The call span carries one `retry_scheduled` event per entry, at `scheduled_at`, with `delay` (core, same stage).
- Conformance F384 pins the entries for each way a retry is scheduled, their order and that a result sent again
  adds none.
