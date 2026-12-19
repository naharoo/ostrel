# 0804. The lines of a reaper's pass, of a liveness check, of a waiting call a listing could not dispatch and of an expired re-attach carry the call id and no trace

- Status: Accepted
- Date: 2026-12-19

## Context

Lines written from a value that holds ids and no trace cannot carry one: the due entry of the expiry index (a reaper's pass), the reference of an attempt (a liveness check), the summary of a listing (a waiting call that was not dispatched) and the refusal of a re-attach for an expired result. A trace on the due entry would be a trace member on the expiry entry of both adapters (a layout change), or a read of the call's record for a log field, which [§28.2](../spec/28-observability.md) says the spec does not allow ([ADR 0649](0649-the-lines-of-a-reaper-a-claim-a-lease-loss-and-a-retry-timer-keep-no-trace-for-now.md)).

## Decision

- These lines keep `call_id` and nothing else of the call; an operator joins them to the trace by that id. The expiry entry gains no trace member and no reaper reads a record for a log line.
- The lines of a retry timer, a waiter, a Responder Session, an undelivered claimed invocation, a re-attach and the result payload carry the trace of their call as [ADR 0474](0474-a-line-of-a-call-carries-the-span-it-belongs-to-decided-in-one-place.md), [ADR 0482](0482-a-session-keeps-the-trace-context-of-each-invocation-it-sent-and-logs-the-lines-of-that-attempt-under-it.md), [ADR 0488](0488-a-re-attachs-lines-carry-the-trace-of-the-record-its-attach-read-and-the-reason-adr-0482-gave-for-leaving-them-out-was-wrong.md) and [ADR 0712](0712-the-lines-of-a-retry-timer-and-of-a-waiter-carry-the-trace-of-their-call-and-the-lines-of-a-registrations-queue-watch-carry-none-because-they-are-not-a-calls.md) decide; §28.2 lists the lines without one.
- The row is deleted.

## Consequences

Housekeeping lines do not join a trace; they join the call by its id. The expiry entry stays as small as it is on both adapters.

## Alternatives considered

- A trace member on the expiry entry: a layout change on two adapters for lines an operator already finds by `call_id`.
- A read of the record for the log field: costs a Backend read on every pass of every reaper.
