# 0716. The fields a frame carries beside a payload have bounds and the floor of a listener's message counts them

- Status: Accepted. Amends [0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md)
- Date: 2026-12-19

## Context

[ADR 0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md) made the floor of `max_message_bytes` a floor and not a guarantee, because the fields a frame carries beside a payload (a user token, a user's identity, the tenant, the trace context) had no bound a caller could not exceed. A payload at a cap near such a field could be refused by the transport, with an error that names no field.

## Decision

- Each field has a bound in `ostrel_proto::frame_bounds`, which core and config both read: a user token 4096 bytes, the identity of a user 4096 (the name and the value of each attribute; a number counts 8, a flag 1), the tenant 256, the idempotency key 256 (the bound it had), the trace context 4663 (`traceparent` 55, `tracestate` 512, baggage 4096).
- The admission refuses a call over a bound as `REJECTED/INVALID_ARGUMENT` with the detail code `FIELD_TOO_LARGE` and a detail that names the field and both sizes. The trace context is read first; the user token is read after the listener's acceptance of user auth (so `USER_AUTH_NOT_ACCEPTED` still wins) and before it is verified; the identity and the tenant are read once the tenant is resolved. A refusal is no refused credential: it does not count in `ostrel_auth_failures_total`.
- The floor of `max_message_bytes` adds `BOUNDED_FIELDS_BYTES` and the listener-wide `metadata.max_total_bytes` to the 17, 286 and 2048 bytes it counted.
- What stays unbounded: the identity of a Client (id and labels, set by the operator's own registry), generated ids, timestamps and the stream limits. None is a size a caller sets.

## Consequences

A caller that sends an oversized field is told which, before the Backend is asked. A payload at a cap is carried unless the operator's own Client labels are extreme. The floor rises by about 13 KiB plus the metadata bound, so a listener configured near its old floor is refused at start with the new least in the message; the default of 32 MiB is far above it. Baggage over 4096 bytes is refused, which W3C allows to 8192: a decision, with the bound easy to raise.
