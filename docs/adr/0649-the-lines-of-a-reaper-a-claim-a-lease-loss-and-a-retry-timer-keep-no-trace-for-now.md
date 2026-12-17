# 0649. The lines of a reaper, a claim, a lease loss and a retry timer keep no trace for now

- Status: Accepted
- Date: 2026-12-18

## Context

A re-attach's lines, a waiter's, a Responder Session's and the result payload line carry `trace_id` and `span_id`
(ADRs 0474, 0482, 0488). The lines a reaper's pass writes for a due entry, the lines about a claim, a
registration's queue watch, a retry timer that could not dispatch, a waiter that could not dispatch or renew and a
re-attach refused for an expired result carry none. M7d's stage 1 was to give them the call's `LogTrace` at the
place it is created, and was not built.

## Decision

- Not built. The values these lines are written under are Backend values that hold ids and no trace: a due entry of
  the expiry index (`ExpiryId` and the subject), a claimed invocation's reference, a registration, an armed retry
  of the node's own timer queue. Putting the trace on them means one of two things. Either every such entry type,
  and the Backend's storage of it on both adapters, grows a trace field, which is a layout change for the sake of a
  log field; or the line reads the call's record for the trace, which `DEFERRED.md` says the spec does not allow (a
  read for a log field is a Backend read the spec does not allow).
- The row stays in `DEFERRED.md` with what was found. The lines that already carry the trace are the ones written
  where the call's record is in hand.

## Consequences

- Those lines do not join their trace. Their `call_id` is on them, and a trace is found from a call id by the call's
  own lines.
- The choice between the two ways is the maintainer's: a trace member on the expiry entry (a layout change, so a
  migration) is the one that keeps every line free of a read.
