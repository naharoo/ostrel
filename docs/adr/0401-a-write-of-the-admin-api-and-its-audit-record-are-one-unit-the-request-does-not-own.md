# 0401. A write of the Admin API and its audit record are one unit the request does not own

- Status: Accepted. Amends [0389](0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md), [0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md), [0391](0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md), [0392](0392-deleting-a-contract-is-refused-while-an-op-of-it-is-in-use-and-names-the-ops.md). Amended by [0427](0427-the-drain-waits-for-the-writes-for-half-of-its-time-left-and-gives-the-audit-flush-the-rest.md)
- Date: 2026-12-15

## Context

Each write route (an operator's cancel, a bulk cancel, a forced removal of a registration, the deletion of a
contract) made its Backend write inside the request's future and recorded it afterwards. The server drops that
future when the client goes away (the connection closes, an HTTP/2 stream is reset) and when the node's drain
ends the serving task. A write the Backend had applied then left no audit record at all, not even a log line,
because the audit log's `record` was never reached. For a bulk the window is the whole request.

## Decision

- Each write handler runs "write, then record" in `WriteTasks::run`, which spawns the unit as a task and awaits
  its handle. A request that is dropped drops the wait, not the unit.
- The node owns the `WriteTasks` and, in its drain, waits until no unit is running before it finishes the audit
  log. The wait is bounded by the drain's deadline; a unit still running then is reported on the log.
- A unit that panics is answered as an internal failure and is no longer waited for.
- A bulk cancel additionally leaves one `call.bulk_cancelled` record with the count so far whatever ends it:
  its failure, its cap, or a panic of the task; the guard is set out with the cap.

Every route has a test that drops the request while its write is held open after the Backend made its change,
releases the write and finds the record; each fails if the unit is run inline.

## Consequences

- An operator who interrupts `curl` cannot make a privileged write unrecorded.
- A write whose Backend never answers keeps its unit alive until the node's drain deadline.
- A panic inside the write loses its record for the single-call routes; the bulk's guard covers its own.

## Alternatives considered

- An intent record before the write: it would also record writes that never happened, and a record per
  intent doubles the audit volume of every write. The unit that cannot be cancelled gives the same guarantee for
  everything but a crash of the process, which no in-process record survives either.
