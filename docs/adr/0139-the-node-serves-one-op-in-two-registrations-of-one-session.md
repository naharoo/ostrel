# 0139. The node serves one op in two registrations of one Session

- Status: Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md)
- Date: 2026-12-07

## Context

[ADR 0087](0087-one-session-for-every-contract-a-responder-serves.md) refused, in the SDK, a program that serves one op in two registrations of one Session, because an invocation named no registration and the runtime could not tell whose credit it used. `Invocation.reg_id` now names it.

## Decision

Every `Invocation` carries the `reg_id` of the registration the claim that returned it was made for. The node has never refused an op in two registrations of a Session, in one group or in two: each registration has its credits and its claim, an invocation is claimed through exactly one of them, a result is accepted for an attempt the Session claimed whichever registration it came through (the attempt reference names it), and deregistering one leaves the other serving. A second registration of an op a Session already holds in the same group is accepted too, and adds its own capacity to the group. Two registrations with one `reg_ref` are still not pinned (`docs/DEFERRED.md`).

What the SDK does with the field, and when it lifts its own build-time refusal of an op in two registrations, is the SDK's.

## Consequences

The edge's own tests pin each of these on the Session. The SDK keeps refusing the program until its responder reads `reg_id`.
