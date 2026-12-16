# 0371. An audit listing examines a bounded number of entries and may return a short page with a cursor

- Status: Accepted. Amends [0355](0355-an-audit-listing-is-newest-appended-first-and-pages-by-a-position-cursor.md). Amended by [0396](0396-the-two-audit-adapters-trim-to-the-future-bound-and-count-a-bounded-page-by-append-time.md)
- Date: 2026-12-14
- Relation: Amends [0355](0355-an-audit-listing-is-newest-appended-first-and-pages-by-a-position-cursor.md)

## Context

A listing filtered by a rare action among a flood of another scanned the whole retention window inside one Lua script, and Redis is single-threaded: every lease renewal, claim and admission waited. The scan bound also ignored `since`.

## Decision

A call examines at most `AUDIT_SCAN_BUDGET` entries, newest first (a constant of `ostrel-backend` that both adapters and the conformance suite share), and returns what matched among them. 0355's "`next` only when a further event matches" no longer holds: **a page may be short, or empty, and still carry a `next`**, which is the id of the last entry examined, whenever the call stopped at its budget; a page with a `next` is a valid page, and a caller pages until `next` is absent. A call that reaches the oldest entry, or fills its page and sees no further match, has no `next`; a call that examines exactly its budget of entries has one even when none is left, and the page it leads to is empty with no `next`.

The Redis listing starts its scan no earlier than the millisecond of `max(now - audit.retention, since)` less the bound of [0372](0372-an-audit-event-dated-beyond-a-bound-past-the-backend-s-time-is-invalid.md), because an entry's id is at most that bound before its event's own millisecond.

A cursor that is **malformed** is `Invalid` on both adapters; one that is well formed but was never handed out is not detected (0355's wording that a cursor the adapter did not hand out is invalid was stronger than either adapter was). F371 pins the bounded call and the cursor.

## Consequences

A listing can no longer hold the Backend for the length of the retention window. A client that expected a full page when more exist sees fewer items and must follow `next`; the Admin API's `GET /audit` already passes a short page and its cursor through.
