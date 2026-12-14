# 0390. A bulk cancel names what it cancels, counts what it cancelled and stops at the first failure

- Status: Accepted. Amended by [0400](0400-claims-of-earlier-adrs-the-code-did-not-bear-out-and-two-small-rules-of-the-read-side.md), [0401](0401-a-write-of-the-admin-api-and-its-audit-record-are-one-unit-the-request-does-not-own.md), [0402](0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md), [0404](0404-a-bulk-cancel-is-bounded-by-a-cap-and-its-record-says-how-far-it-got.md), [0405](0405-a-write-body-over-the-limit-is-413-a-body-not-sent-as-json-is-415-and-the-in-use-refusal-is-a-problem.md), [0406](0406-an-operators-cancel-names-the-control-subject-with-a-prefix-a-client-id-may-not-have.md)
- Date: 2026-12-14

## Context

`POST /calls:cancel` cancels every call a filter `{op?, client_id?, tenant?, state?}` matches, on an operator's behalf, and returns a count; it is audited. The spec says nothing about an empty filter, a call admitted while the bulk runs, a Backend that fails midway, or what the count counts. The bulk reads the Backend's paged `calls`, one page at a time, and cancels each call as [ADR 0389](0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md) does.

## Decision

- The body is `{"op"?, "clientId"?, "tenant"?, "state"?, "reason"}`, camelCase as every answer of the Admin API is; a member is text and not empty, `state` is a call state or `NON_TERMINAL`, and any other member is a 400. A body that names none of the four filter members is refused 400, because cancelling everything by omission is not a default: a caller who means every call in progress says `{"state": "NON_TERMINAL"}`. The refusal is audited as a refused `call.bulk_cancelled`.
- A filter that names no state lists the calls still in progress: a finished call has nothing to cancel, and a listing that returned them would read every call the Backend holds. A filter that names a state lists it as asked, and cancels nothing in `COMPLETED`.
- The bulk reads the Backend's time once, before the first page, and cancels only the calls admitted at or before it. A call admitted while the bulk runs is not cancelled, though it matches the filter: the operator named what existed when they asked.
- The count is the number of cancels the bulk made: a call it found finished, already stopping from an earlier cancel, or gone is listed and not counted, and a cancel that a concurrent request made first is not this bulk's.
- The first Backend failure, of the clock, a listing or a cancel, stops the bulk. The answer is the problem of that failure (503 when the Backend did not answer, 500 otherwise) with `cancelled` and `partial`, `partial` being true when `cancelled` is above zero. A bulk cannot be rolled back, and the operator can send it again: the calls it cancelled are not counted twice.
- One record is audited per bulk, `call.bulk_cancelled` with target `calls` and the details `filter` (the members named, as `name=value` joined by `,`), `cancelled` and `reason`. A partial bulk is `accepted` with a `partial` detail naming the failure; a bulk that failed before it cancelled anything, and a refused body, are `denied`.
- A page is 100 calls.

## Consequences

An operator learns exactly what the bulk did, also when it did not finish. A bulk of calls that all finish while it runs counts only the ones it cancelled. A bulk over a Backend with very many calls in progress is long; it is not bounded by a count, and the request's own timeout is the bound of the caller's wait.
