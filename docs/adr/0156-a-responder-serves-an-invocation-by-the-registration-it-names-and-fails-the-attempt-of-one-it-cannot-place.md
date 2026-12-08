# 0156. A responder serves an invocation by the registration it names and fails the attempt of one it cannot place

- Status: Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md)
- Date: 2026-12-08

## Context

[ADR 0087](0087-one-session-for-every-contract-a-responder-serves.md) routed an invocation to the registration that serves its op, and so refused a program that serves one op in two registrations and could not answer an unreadable invocation of a responder with several. `Invocation.reg_id` now names the registration the claim was made for ([ADR 0139](0139-the-node-serves-one-op-in-two-registrations-of-one-session.md)). The spec says no sentence about what a responder does with an invocation whose `reg_id` it does not hold.

## Decision

- **Routing.** The responder charges an invocation to the registration its `reg_id` names, finds the handler in that registration, and records the registration as the owner of the attempt. The op never routes. One op may be served by two registrations of one program, in two groups or with two capacities; the build still refuses one contract in one group twice and a label declared twice.
- **A `reg_id` the responder does not hold**, among them one it held in an earlier Session and the node never re-bound: the attempt is answered `RESPONDER_FAILED` with the fixed detail "the responder holds no registration of the invocation" and no detail code, and the Session goes on. A registration the node has not confirmed in the Session that is open counts as not held, as a Session's credits start at none: so the `reg_id` of a resumed registration that the node has not yet re-bound is answered this way too. No credit is charged, and none is owed: the node spent a credit of the registration the `reg_id` names, which is no registration of this Session, so no credit count of the responder is off. The `reg_id` is logged.
- **A `reg_id` that is no id, or absent**, is an unreadable invocation: the attempt is answered with the failure it was before ("the responder cannot read the invocation"). A responder of one registration charges it to that registration, as before; a responder of several charges none, and the Session goes on instead of ending, so that a frame the responder cannot place costs one attempt and never the responder. The node spent a credit of one registration of the Session that the frame no longer names, and the responder cannot tell which, so it cannot give that credit back: the responder counts one more credit of that registration as unused than the node holds, and grants it one credit fewer than it could, once per such frame, until the Session ends. It never over-grants. A node whose frames keep losing their `reg_id` fails every attempt it claims and shrinks the registrations it does it to, which is loud; the reconnect that ends the Session gives every registration its credits back.
- **An unreadable invocation that names a held registration** is charged to it, as an unreadable invocation of a responder of one registration always was.
- **An invocation through a registration that does not serve its op** is answered with the failure for an op without a handler, and charges that registration.
- The handler context does not expose `request_type` or `response_type`: the list of the context in the spec does not name them, and no handler reads them. The SDK ignores both fields of `Invocation`.

## Consequences

The Session violation for an invocation no registration could be charged to is gone: a responder no longer ends on a frame it cannot place. `RegistrationError::OpServedTwice` is gone with the refusal it named. A node that sends an invocation without `reg_id` fails every attempt it claims for a responder, which is loud and never a silent drop.

## Alternatives considered

- Ending the Session on an unknown `reg_id`, as an unrequested credit does: a stale id after a resume would cost every attempt in flight, for a frame whose attempt can be failed alone.
- Charging an unknown `reg_id` to the registration that serves the op: it can be the wrong registration's credit, and it routes by op again.
