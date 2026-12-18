# 0598. An audit record of the control port takes its trace id and span id from the `traceparent` of the request

- Status: Accepted. Amends [0457](0457-an-audit-record-of-a-cancel-takes-its-trace-from-the-record-the-cancel-read-and-an-audit-log-reads-it-late-where-none-was-read.md)
- Date: 2026-12-17

## Context

An audit record carries the trace id of its request, or empty; a cancel takes the trace of the call it cancels ([ADR 0457](0457-an-audit-record-of-a-cancel-takes-its-trace-from-the-record-the-cancel-read-and-an-audit-log-reads-it-late-where-none-was-read.md)), and the control port read none from a request header.

## Decision

The Admin API reads W3C Trace Context's `traceparent`: four fields (`version-trace_id-parent_id-flags`), lower-case hex of 2, 32, 16 and 2 digits, neither id all zero, version `ff` never, and a version `00` header with no field after the four. A later version is read by its first four fields. A header that is not one, or that is sent more than once, names no trace. The trace id and the parent id become the record's `trace_id` and `span_id`, for allowed and refused requests alike; a record about a call keeps the trace of the call, as ADR 0457 says.

## Consequences

A write that is not about a call can be cross-referenced to the trace of the request that made it. A client that sends no `traceparent` leaves the fields empty as before.

## Amendment (round F1)

The UI's own audit records (`control.login`, and `control.denied` of the UI) take the trace and span ids of the request's `traceparent` by the same rule.
