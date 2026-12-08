# 0139. The node serves one op in two registrations of one Session

- Status: Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md)
- Date: 2026-12-07

## Context

[ADR 0087](0087-one-session-for-every-contract-a-responder-serves.md) refused, in the SDK, a program that serves one op in two registrations of one Session, because an invocation named no registration and the runtime could not tell whose credit it used. `Invocation.reg_id` now names it.

## Decision

Every `Invocation` carries the `reg_id` of the registration the claim that returned it was made for. The node has never refused an op in two registrations of a Session, in one group or in two: each registration has its credits and its claim, an invocation is claimed through exactly one of them, a result is accepted for an attempt the Session claimed whichever registration it came through (the attempt reference names it), and deregistering one leaves the other serving. A second registration of an op a Session already holds in the same group is accepted too, and adds its own capacity to the group. Two registrations with one `reg_ref` are two registrations: each is answered `Registered` with that `reg_ref` and a `reg_id` of its own, and nothing the node does reads the reference again.

Deregistering a registration takes the attempts it claimed out of the Session's hold with it, and leaves them running: the Backend still holds each for the Session, so a result for it is accepted and a heartbeat renews it and brings it back into the Session's hold. A stop of such an attempt is not sent as a `CancelInvocation` the moment it happens, because the Session no longer holds the attempt, and the heartbeat answers it with the stop. The group limit counts the attempts of the group, whichever registration of whichever Session claimed them.

What the SDK does with the field, and when it lifts its own build-time refusal of an op in two registrations, is the SDK's.

## Consequences

An `Invocation` can name a `reg_id` the responder has already given up: a claim whose answer was lost and that the Backend still holds for a registration the responder deregistered is repeated, and what the repeat returns is sent ([ADR 0140](0140-a-drain-claims-nothing-more-for-the-session-and-is-answered-once.md)). The node may send such an invocation, and the responder answers it as an invocation it cannot serve: the SDK fails that attempt with an error that names the `reg_id`, so the attempt ends through its result and not through its lease.

The edge's own tests pin each of these on the Session. The SDK keeps refusing the program until its responder reads `reg_id`.
