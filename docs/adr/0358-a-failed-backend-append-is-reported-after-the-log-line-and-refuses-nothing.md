# 0358. A failed Backend append is reported after the log line and refuses nothing

- Status: Accepted. Amended by [0373](0373-recording-an-audit-entry-never-waits-for-the-backend-and-what-cannot-be-stored-is-reported-with-its-id-and-action.md)
- Date: 2026-12-14

## Context

Every write surface of the control plane will append. If an append that fails failed the action, a Backend hiccup would refuse every cancel and every push; if it were dropped without a trace the log would lie by omission.

## Decision

The log line is written **first**, before the append is attempted, so the record exists whatever the Backend does. An append that fails is **reported**: an `ERROR` line on target `ostrel::audit` names the event id, the action and the error, and says that the log line is the only copy. The failure **does not undo, refuse or delay the answer to** the action it records, which has happened by the time it is recorded; a **denial** stands whether or not its record is stored, so a failed append can never grant what a check refused. `AuditLog::record` returns nothing the caller could drop by mistake. The test holds the append open (a held call of the faulty Backend), reads that the log line is already there, lets the append fail and reads the error line and that the action was not refused.

## Consequences

No Backend outage turns into a control-plane outage, and no record is lost without a line saying so. The cost is that an audit record can exist only in the log: an operator who must have every record reads the log as well as the Backend. A node that cannot append stays quiet in the Backend until it can; there is no retry queue, so a record appended during an outage is not appended later.

## Alternatives considered

Refusing the action when the append fails: rejected, a Backend hiccup would take the control plane down with it and the action's own effect cannot be undone. A retry queue in memory: rejected here, a record that waits is lost with the node and a bounded queue needs a second decision about what to drop.
