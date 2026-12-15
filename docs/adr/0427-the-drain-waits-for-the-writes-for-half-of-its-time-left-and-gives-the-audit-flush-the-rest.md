# 0427. The drain waits for the writes for half of its time left and gives the audit flush the rest

- Status: Accepted. Amends [0401](0401-a-write-of-the-admin-api-and-its-audit-record-are-one-unit-the-request-does-not-own.md)
- Date: 2026-12-15

## Context

[ADR 0401](0401-a-write-of-the-admin-api-and-its-audit-record-are-one-unit-the-request-does-not-own.md) bounded
the wait for the control port's writes, and then the flush of the audit log, by the drain's one deadline. A write
the Backend never answers took the whole of it, so the flush began with no time left and abandoned the append in
flight and every record still queued, leaving the log line as their only copy.

## Decision

- The wait for the writes ends at half of the time that is left before the drain's deadline, measured when the
  wait begins; it ends sooner when no write runs.
- The audit flush has the time from there to the deadline, and ends sooner when its queue is empty.
- A write still running at the end of its half is reported on the log as before and continues in a task of its
  own; its record, if it makes one after the flush has begun, is a log line only.
- A bulk whose write fails as a whole records and answers the cancels its progress counter holds, not zero.
  Every other route's record is unchanged.

## Consequences

- A write that never ends costs the drain half of its time and no earlier record.
- A write that would have finished in the second half of the time is no longer waited for.
