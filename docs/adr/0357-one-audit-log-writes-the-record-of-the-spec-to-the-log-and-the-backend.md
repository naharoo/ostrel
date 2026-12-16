# 0357. One audit log writes the record of the spec to the log and the Backend

- Status: Accepted. Amended by [0372](0372-an-audit-event-dated-beyond-a-bound-past-the-backend-s-time-is-invalid.md), [0373](0373-recording-an-audit-entry-never-waits-for-the-backend-and-what-cannot-be-stored-is-reported-with-its-id-and-action.md), [0375](0375-a-value-cannot-forge-a-detail-or-a-line-of-an-audit-log-line.md)
- Date: 2026-12-14

## Context

[§28.4](../spec/28-observability.md) names the record `{id, ts, actor, action, target, details, outcome, trace_id}`; the proto field of the time is `at_unix_us`. Only the control port's four events were logged, each by its own call, with `Debug`-quoted values and no id, client id or trace id.

## Decision

`AuditLog` in `ostrel-core` is the one writer. It dates a record by Backend time, gives it an id (a UUID version 7), writes the log line (target `ostrel::audit`, always) and, when `audit.store_in_backend` is on, appends the same event. The proto field stays `at_unix_us`; the log line says `ts`, in Unix microseconds, and the Admin API will say `ts` in JSON. Values in the log line are plain text, not `Debug`-quoted; `details` are named string facts, written `name=value` and joined by `; `. An action is a variant of `AuditAction`, so a later work package adds its action where it raises it. A Backend takes an event sent again by its id once and keeps the first (F366), and refuses one without an id or an action, or dated before the Unix epoch (F367). `ostrel-control` receives the log in its state.

## Consequences

A record has one shape in the log and in the Backend, and a new event is one enum variant and one call. The log line of the control port changed format; nothing parsed it.

## Alternatives considered

A trait for the sink: rejected because the Backend, the one port that matters, is already the seam, and a log-only log takes no Backend.
