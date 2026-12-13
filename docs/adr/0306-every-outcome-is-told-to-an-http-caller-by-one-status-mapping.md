# 0306. Every outcome is told to an HTTP caller by one status mapping

- Status: Accepted
- Date: 2026-12-13

## Context

[§24.7](../spec/24-edge-http.md) is a mapping, and a mapping has one home. A rejection of the admission, a refusal of the edge and the outcome of a call must not be told by three tables, and stage 3 and M5b add callers.

## Decision

1. `ostrel_edge_http::status` holds the table: `status_of(&Outcome)` and `problem(&Outcome, &ProblemExtras)`. **A rejection is told as the outcome it ends the call with**, so no refusal has a mapping of its own: the admission's `outcome_via(Header)`, the edge's own refusals and a call's outcome all pass through `status_of`.
2. `STREAM_INTERRUPTED` has no status and is told `500` if it ever reached a request ([ADR 0299](0299-stream-interrupted-reaches-an-http-caller-only-as-an-sse-final-event.md)); `INCOMPATIBLE_CONTRACT` and `SDK_UNSUPPORTED` are `502`.
3. The problem document is the one of §24.7, with `rejectReason` added to `outcome` where there is one, `appError` as `{type, message, retryable, payload}` where `payload` is the declared error as JSON of its message type (decoded with the call's revision by the part that answers, `null` where it cannot be), and `branches` for an `INCOMPLETE` broadcast.
4. `Retry-After` is the retry time in whole seconds rounded **up** (at least 1), and `retryAfterMs` the milliseconds rounded up, so a retry is never early. `Ostrel-Call-Id`, `Ostrel-Outcome` and `Ostrel-Attempts` (when above zero) name the outcome on every response, `WWW-Authenticate: Bearer` is set on `401`.
5. `RateLimit` and `RateLimit-Policy` are not emitted: the outcome carries neither the quota's name nor its window. [`DEFERRED.md`](../DEFERRED.md) holds the row.

## Consequences

Adding a code or a reason changes one `match`, and the compiler names every place that must follow.

## Amendment (2026-12-13, the review of stage 2 of M5a)

1. **A route that does not take the method is `405` by this mapping.** The edge had set the status of that response after the problem document was built, so the document said `"status": 400` and the table did not hold the row. It is now `REJECTED/UNSUPPORTED` with the detail code `METHOD_NOT_ALLOWED` (`ostrel_proto::detail_code`), which `status_of` maps to `405`; the edge adds `Allow`. A test holds the invariant that the `status` member of every problem document the edge answers equals the HTTP status of its response.
2. **Decision 5 named the wrong reason.** The edge does hold the name of the quota that refused (`AdmissionError::Throttled { quota, .. }`); what it lacks is the quota's window and limit, which the headers of the IETF draft carry. The deferral stands.
