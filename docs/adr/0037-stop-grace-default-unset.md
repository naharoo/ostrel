# 0037. `stop_grace` is unset by default

- Status: Accepted. Refines L32/L33 in [0004](0004-delivery-outcomes-retries.md)
- Date: 2026-12-03

## Context

Under L32 and L33, a deadline-exceeded or cancelled attempt keeps its dedup record, quota and group slots until the Responder stops. A handler that ignores cancellation can therefore hold those resources until its lease is lost. A grace limit would free them sooner, at the risk of a duplicate running alongside the original.

## Decision

`housekeeping.stop_grace` is optional and unset by default. Unset means strict L32/L33: a stopping attempt holds its dedup record, quota and group slots until the handler stops, acknowledges the cancel, or loses its lease.

Operators may set it (5m is recommended for production in the example config), accepting that the dedup record can be released while a non-pre-emptible handler still runs.

## Consequences

- The default never allows a duplicate to run concurrently with a stopping original.
- Without `stop_grace`, a misbehaving handler can hold quota and group slots for as long as it keeps heartbeating.
- Setting `stop_grace` is an explicit, documented trade of safety for liveness.
