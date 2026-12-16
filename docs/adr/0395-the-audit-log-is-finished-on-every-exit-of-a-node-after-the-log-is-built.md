# 0395. The audit log is finished on every exit of a node after the log is built

- Status: Accepted. Amends [0373](0373-recording-an-audit-entry-never-waits-for-the-backend-and-what-cannot-be-stored-is-reported-with-its-id-and-action.md)
- Date: 2026-12-15
- Relation: Amends [0373](0373-recording-an-audit-entry-never-waits-for-the-backend-and-what-cannot-be-stored-is-reported-with-its-id-and-action.md)

## Context

[ADR 0373](0373-recording-an-audit-entry-never-waits-for-the-backend-and-what-cannot-be-stored-is-reported-with-its-id-and-action.md) says every record that is not stored ends with an ERROR line. `AuditLog::finish` was awaited only at the end of the drained path, so a node stopped during its start, or one that aborted, left the worker to a runtime that was ending: records queued (`node.started` first) were lost without a line, and 0373 named only a killed process as an exception.

## Decision

The start hands the log it built to the guard of what it took (`Taken`), as it does its lease. A start that ends stopped or aborted finishes the log after it gave the lease back, waiting up to five seconds on the node's own timer for the queue to be appended; the records still queued, and the one being appended, are then reported as not stored. A drained node still finishes the log at the end of its drain, within the time its drain is given. The worker of the log keeps the logger of the code that started it, as the leave of a lease does, so the line is written by the logger the node was given.\n\nThe node-level tests hold the audit append closed through the faulty Backend's `hold_audit_appends` and read the "not stored" line for `node.started`: one for the drain, one for a start stopped before the contracts load. Each fails when its `finish` is removed.

## Consequences

A start that is dropped (its future cancelled) still depends on the runtime living long enough to run the worker, as a dropped start's leave does; nothing finishes the log from the drop. A record is lost without a line only when the process dies, as 0373 says.
