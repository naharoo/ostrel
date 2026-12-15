# 0442. An audit record about a call carries the call's trace id, read after the cancel took effect

- Status: Accepted. Amended by [0457](0457-an-audit-record-of-a-cancel-takes-its-trace-from-the-record-the-cancel-read-and-an-audit-log-reads-it-late-where-none-was-read.md)
- Date: 2026-12-15

## Context

The Backend's answer to a cancel names the call, its states and its outcome but not the trace the call belongs to,
so the `call.cancelled` record of a party's or an operator's cancel had an empty trace id while every log line of the
call carries it. The cancel itself reads no record for an operator and for the maker of a call.

## Decision

A cancel that took effect (the Backend made it) reads the call's record once afterwards and the audit record
carries the trace id of its `traceparent`; a call that cannot be read, or whose caller sent no usable trace, leaves
the trace id empty. The read never decides the cancel and a repeat that made nothing records nothing and reads
nothing. The Backend port is unchanged. A bulk cancel's single record names no call and carries none.

## Consequences

One extra Backend read per cancel that took effect, off the path that decides it. A later change that makes the
cancel's answer carry the trace id would remove the read, at the cost of a port change with conformance tests on
both adapters.
