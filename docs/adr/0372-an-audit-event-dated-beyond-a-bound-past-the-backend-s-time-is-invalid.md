# 0372. An audit event dated beyond a bound past the Backend's time is invalid

- Status: Accepted. Amends [0357](0357-one-audit-log-writes-the-record-of-the-spec-to-the-log-and-the-backend.md)
- Date: 2026-12-14
- Relation: Amends [0357](0357-one-audit-log-writes-the-record-of-the-spec-to-the-log-and-the-backend.md)

## Context

Neither adapter bounded an event's time from above, so one event dated far ahead hid behind it every later entry from the head-of-line trim of the memory adapter and the sweeps. The node fell back to the host clock when Backend time could not be read, a second time source for a Backend record.

## Decision

An event dated more than `AUDIT_FUTURE_BOUND` (60 s) past the Backend's own time is refused `Invalid` on both adapters; an event at the bound is kept (F370). The node no longer falls back to `local_now`: when Backend time cannot be read the record is written to the log with `ts=0`, its append is reported as not stored with the reason, and nothing is sent to the Backend.

## Consequences

A node whose clock offset is more than the bound ahead of the Backend loses its Backend records, loudly, each with an ERROR line; its log lines stay. Sixty seconds is far beyond what the offset of a synchronised node reaches.
