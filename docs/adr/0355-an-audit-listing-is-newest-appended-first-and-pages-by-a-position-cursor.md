# 0355. An audit listing is newest appended first and pages by a position cursor

- Status: Accepted; Amended by [0370](0370-the-redis-audit-stream-is-one-stream-appended-with-xadd-and-trimmed-minid-and-an-append-is-not-idempotent-by-id.md), [0371](0371-an-audit-listing-examines-a-bounded-number-of-entries-and-may-return-a-short-page-with-a-cursor.md)
- Date: 2026-12-14

## Context

`Backend::audit` takes a filter and a page, and the spec fixes neither an order nor what a cursor means. The Admin API reads it (`GET /audit`), and an operator wants the latest action first. A listing is read while events are appended, so a cursor must neither repeat nor skip one.

## Decision

The listing is **newest appended first**. A cursor is a position in the order of appending: a page holds the events appended before the cursor, so an event appended between two pages is on neither of the pages that follow and the first page of a new listing starts with it. A page's `next` is present only when a further event matches the filter, so a page that holds exactly what is left has none. A cursor the adapter did not hand out is `Invalid`. `AuditFilter.action` matches exactly; `since` includes the instant it names. An event whose retention has ended is absent from every listing whether or not it was deleted.

## Consequences

An operator reads the log from the latest event without a cursor, and paging is stable under appends (F361, F362). Each adapter keeps its own cursor format: the memory adapter a sequence number, the Redis adapter a stream id. A page of a filter that matches rarely costs a scan up to the retention window; the Redis scan is bounded by the oldest millisecond retention keeps.

## Alternatives considered

Oldest first, as a stream is read: rejected because the operator's question is almost always what happened last, and a cursor that pages forward from the start never reaches the present while events are appended.
