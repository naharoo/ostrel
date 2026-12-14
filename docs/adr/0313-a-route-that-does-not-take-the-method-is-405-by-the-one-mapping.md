# 0313. A route that does not take the method is 405 by the one status mapping, and `RateLimit` is deferred for the quota's window, not its name

- Status: Accepted. Amends [0306](0306-every-outcome-is-told-to-an-http-caller-by-one-status-mapping.md)
- Date: 2026-12-13

## Context

[ADR 0306](0306-every-outcome-is-told-to-an-http-caller-by-one-status-mapping.md) says every refusal passes through `status_of`. The edge had set the status of a wrong-method response after the problem document was built, so the document said `"status": 400` and the table did not hold the row. Its decision 5 also gave a wrong reason for not emitting `RateLimit`: the outcome carries neither the quota's name nor its window.

This ADR amends [ADR 0306](0306-every-outcome-is-told-to-an-http-caller-by-one-status-mapping.md).

## Decision

1. **A route that does not take the method is `405` by the mapping.** It is `REJECTED/UNSUPPORTED` with the detail code `METHOD_NOT_ALLOWED` (`ostrel_proto::detail_code`), which `status_of` maps to `405`; the edge adds `Allow`. A test holds the invariant that the `status` member of every problem document the edge answers equals the HTTP status of its response.
2. **The reason for the deferral is the window.** The edge does hold the name of the quota that refused (`AdmissionError::Throttled { quota, .. }`); what it lacks is the quota's window and limit, which the headers of the IETF draft carry. `RateLimit` and `RateLimit-Policy` stay deferred, as decision 5 of ADR 0306 says.

## Consequences

No response says one status in its document and another in its header. The `DEFERRED.md` row names the true gap.
