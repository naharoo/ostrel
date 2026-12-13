# 0319. `Prefer` is read as one list, and a wait ends when the call changes state

- Status: Accepted
- Date: 2026-12-14

## Context

`Prefer` is a list of preferences (RFC 7240) and can be sent in several lines. The spec names `respond-async`
and `wait=<seconds>` (at most sixty) and says a `GET` of a call "long-polls until state changes or N elapses".

## Decision

1. **Every `Prefer` line is read as one list**, as `Accept` is ([ADR 0312](0312-a-header-a-call-takes-once-is-read-once-and-accept-is-a-list.md)).
   A preference the edge does not know, or whose value it cannot read, is ignored; where `wait` is given more
   than once the first one is the one, and it is capped at sixty seconds.
2. **A wait ends when the call's state, or its cancel flag, differs from what the first read found**, or when
   the wait runs out, which answers with the call as it was last read. A change of its progress alone does not
   end the wait. A call that had ended at the first read is answered at once and asks for no wait; `wait=0`
   reads once.
3. **The watch of the call is opened before the first read**, and the call is read again at every poll
   (`housekeeping.poll_interval`) for a Backend that announces nothing.
4. **A call that turns unknown while waited on is answered as an unknown call**, not with the last status.

## Consequences

- A client that long-polls does not receive a response per progress report.
- A wait that runs out is never staler than one poll interval.
