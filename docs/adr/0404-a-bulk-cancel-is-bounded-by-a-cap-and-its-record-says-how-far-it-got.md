# 0404. A bulk cancel is bounded by a cap and its record says how far it got

- Status: Accepted. Amends [0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md). Amended by [0425](0425-a-bulk-cancel-is-bounded-in-the-calls-it-looks-at-as-well-as-in-the-cancels-it-makes.md)
- Date: 2026-12-15

## Context

[ADR 0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md)
said "the request's own timeout is the bound of the caller's wait". The control port has no request timeout, so
one bulk made one Backend round trip per matching call with no bound on the number of calls and held its stream
for as long as that took. The audit spec names the bulk's detail `count`; the record wrote `cancelled`. The
filter was recorded as `name=value` joined by commas with neither escaped, and a bulk that failed before its first
cancel recorded only the error.

## Decision

- One request makes at most **1,000 cancels**. The count is of cancels this bulk made, so a call found finished
  or already stopping does not use the cap. The listing stops at the cap and does not read on.
- The answer is `{"cancelled", "more"}`. `more` is true when the bulk stopped at the cap with calls of the
  listing left unread, which may include calls this bulk's own cancels have not yet finished; the operator
  repeats the request and a repeat that finds nothing answers `cancelled: 0, more: false`. The record carries
  `more=true` in that case and nothing otherwise.
- The detail of the record is named `count`, as the audit spec names it. The answer keeps `cancelled`.
- A filter value is recorded with `\`, `,` and `=` escaped, so a value cannot pass for another member.
- A bulk that failed before its first cancel still records its filter, its count of zero, its reason and the
  failure, with outcome `denied`.
- The write counts into a counter the route holds. A guard in the route's task leaves one `call.bulk_cancelled`
  record, outcome `unconfirmed` and `partial=the bulk did not finish`, with the count so far, when the task ends
  without an answer: a panic of the write, or a runtime that stops.

## Consequences

- The wait of a bulk is bounded by 1,000 Backend round trips, and ADR 0390's claim about a request timeout is
  withdrawn.
- A caller that wants more than 1,000 repeats the request.
- A cancel the Backend made but whose answer was lost with the task is not counted: the guard says so by its
  outcome.
