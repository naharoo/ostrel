# 0013. Quotas and capacity

- Status: Accepted
- Date: 2026-12-03

## Context

Ostrel protects Responders from too much load and shares capacity fairly between Callers. Two separate mechanisms are needed: Caller quotas, which limit what a Caller may submit, and Responder capacity, which limits what a Responder receives. These items come from the former ledger section "Quotas & capacity".

## Decision

- **L106.** Caller quotas in cluster config and Op Policy keyed by CEL expression (tenant, client.id, user.subject); stackable; rate (GCRA token bucket) and concurrency (max in-flight per key).
- **L107.** Checked at admission after auth & validation, before dedup claim; rejection = THROTTLED with retry_after hint + RateLimit/Retry-After headers on HTTP.
- **L108.** Exact limits by default enforced in backend; concurrency slots tied to call records with expires_at; opt-in local mode (limit ÷ node count).
- **L109.** Responder capacity = pull model: invocation credits on Session; Ostrel only dispatches to responders with credits; same credit concept as streams.
- **L110.** All responders at capacity → wait up to `wait_for_responder`, then `OVERLOADED` (retry-safe; nothing ran).

## Consequences

- Exact quotas cost a Backend round trip at admission; local mode trades accuracy for latency.
- Concurrency slots expire with their call records, so a crashed Node cannot leak slots forever.
- The pull model means Responders never receive more than they asked for, at the price of credit bookkeeping in every SDK.
- `THROTTLED` and `OVERLOADED` are both retry-safe but mean different things: the Caller is over its quota versus the Responders are saturated.
