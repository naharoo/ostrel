# 0373. Recording an audit entry never waits for the Backend, and what cannot be stored is reported with its id and action

- Status: Accepted. Amends [0357](0357-one-audit-log-writes-the-record-of-the-spec-to-the-log-and-the-backend.md), [0358](0358-a-failed-backend-append-is-reported-after-the-log-line-and-refuses-nothing.md). Amended by [0395](0395-the-audit-log-is-finished-on-every-exit-of-a-node-after-the-log-is-built.md)
- Date: 2026-12-14
- Relation: Supersedes [0358](0358-a-failed-backend-append-is-reported-after-the-log-line-and-refuses-nothing.md) in what it says of the delay; amends [0357](0357-one-audit-log-writes-the-record-of-the-spec-to-the-log-and-the-backend.md)

## Context

0358 said a failed append "does not delay the answer", but the append was awaited on the request path, so a slow Backend delayed every push and every denial, and a handler dropped by a disconnecting client or a stopping node abandoned the append with no line at all, which broke "no record is lost without a line saying so".

## Decision

The log line is written inline, first, always. The Backend append goes through a bounded queue (256 records) drained by one task; `AuditLog::record` returns at once. The node's drain awaits the task (`AuditLog::finish`) after its listeners and the control port have stopped and before the process ends, up to the end of the drain; what is then still queued, and the append in flight, are given up.

A record that cannot be stored gets the ERROR line with its id and action and says its log line is its only copy, in each case: the Backend refused or failed the append, the queue was full, the node was stopping (the queue already closed), the drain gave up on it, or Backend time could not be read. A request dropped by its client has already queued its record, so none is lost to a drop. Each case is tested by holding the append open. `node.started` is queued like the rest. The record's `actor.client_id` is empty on the control port, because the control principal carries no client id; it is filled when the principal carries one.

## Consequences

No Backend latency reaches an operator's request. A record queued when the process is killed is lost; its log line is the copy, as it was for any append in flight.
