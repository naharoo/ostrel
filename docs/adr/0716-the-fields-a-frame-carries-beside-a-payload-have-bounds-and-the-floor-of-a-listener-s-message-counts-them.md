# 0716. The fields a frame carries beside a payload have bounds and the floor of a listener's message counts them

- Status: Accepted. Amends [0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md)
- Date: 2026-12-19

## Context

[ADR 0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md) made the floor of `max_message_bytes` a floor and not a guarantee, because the fields a frame carries beside a payload (a user token, a user's identity, the tenant, the trace context) had no bound a caller could not exceed. A payload at a cap near such a field could be refused by the transport, with an error that names no field.

## Decision

- Each field has a bound in `ostrel_proto::frame_bounds`, which core and config both read: a user token 8192 bytes, the identity of a user 8192, the tenant 256, the idempotency key 256 (the bound it had), and a trace context in three parts, each with its own bound (`traceparent` 55, `tracestate` 512, baggage 4096).
- The identity counts what its message takes, not the bytes of its names and values: the subject as the id and each attribute with its name, its value and the tags and lengths that frame them. Many small attributes cannot take several times their count, and the id is counted beside the attributes.
- The user token and the identity are 8192, not 4096: the tokens an enterprise identity provider issues for a user in many groups go over 4 KiB, and refusing them would refuse valid users on every call. The floor pays about 8 KiB more for it, which is negligible against the 32 MiB default. The baggage stays at 4096, which W3C allows to 8192.
- The admission refuses a call over a bound as `REJECTED/INVALID_ARGUMENT` with the detail code `FIELD_TOO_LARGE` and a detail that names the field (the user token, the tenant, the identity, the `traceparent`, the `tracestate` or the baggage) and both sizes. The trace context is read first; the user token is read after the listener's acceptance of user auth (so `USER_AUTH_NOT_ACCEPTED` still wins) and before it is verified; the identity and the tenant are read once the tenant is resolved. A refusal is no refused credential: it does not count in `ostrel_auth_failures_total`. The idempotency key and the custom metadata are refused by their own rules, with no detail code.
- The floor of `max_message_bytes` (`ostrel_config::least_message_bytes`) adds to the 17, 286 and 2048 bytes it counted `BOUNDED_FIELDS_BYTES` (the bounds and the tags and lengths that frame them), the 512 bytes of `INVOCATION_FIXED_FIELDS_BYTES` (the ids, numbers and timestamps of an invocation), the listener-wide `metadata.max_total_bytes` and the framing of each of the `metadata.max_entries` entries (9 bytes). A test builds the largest invocation and the largest call header, every bounded field at its bound beside a payload at the cap, and holds both to the floor; an end-to-end scenario sends such a call through a listener at the floor, plain and sealed.
- What stays unbounded: the identity of a Client (id and labels, set by the operator's own registry), generated ids, timestamps and the stream limits. None is a size a caller sets.

## Consequences

A caller that sends an oversized field is told which, before the Backend is asked. A payload at a cap is carried unless the operator's own Client labels are extreme. The floor rises by about 21 KiB plus the metadata bound, so a listener configured near its old floor is refused at start with the new least in the message; the default of 32 MiB is far above it. Baggage over 4096 bytes is refused, which W3C allows to 8192: a decision, with the bound easy to raise. The raise of the user token and the identity from 4096 to 8192 is a decision the merge phase took for the maintainer, who may lower it.
