# 0135. A Drain is answered by a Drained frame on a Session that lists drain_ack

- Status: Accepted. Amends [0079](0079-grpc-edge-for-responders.md). Amended by [0140](0140-a-drain-claims-nothing-more-for-the-session-and-is-answered-once.md)
- Date: 2026-12-07

## Context

A responder that drains sends `Drain` and then closes. An invocation the node claimed for the Session while it read the `Drain` reaches a responder that has already closed, and ends `RESPONDER_LOST` through its lease ([§18.1](../spec/18-responders.md)). The spec names no answer to `Drain` and no capability for one.

## Decision

`SessionServerFrame` gains `Drained drained = 14`, an empty message. This amends [0079](0079-grpc-edge-for-responders.md), where `Drain` is answered by no frame. A node answers the first `Drain` of a Session with exactly one `Drained`, after the last invocation it sent on that Session, and sends no invocation on it afterwards; a later `Drain` is answered by nothing and is not an error ([ADR 0140](0140-a-drain-claims-nothing-more-for-the-session-and-is-answered-once.md)). The rule binds the node's claims, not only its frames: once the node reads `Drain` it starts no new claim for that Session; a claim it began before it read `Drain` whose answer is unknown (it may have taken invocations only a repeat returns) is repeated within the claim replay window, and what such a repeat returns is sent before `Drained`. It sends every invocation it had claimed for the Session before it sends `Drained`. A responder that waits for `Drained` before it closes loses no claimed attempt.

A responder written before this frame cannot read it, so `Drained` is used only when both sides list the new capability `drain_ack`, added to [§30.9](../spec/30-sdks-codegen.md): the node sends it only to a Session whose `Hello.capabilities` lists it, and a responder waits for it only on a Session whose `Welcome.capabilities` lists it. On any other Session no `Drained` is sent, and the drain otherwise behaves as on every Session: credits stop, and a `Register` after a `Drain` is a protocol violation whether or not the Session lists `drain_ack`. The SDK as it stands treats a `Drained` it did not ask for as a frame a responder of unary ops never receives.

After it sends `Drain` a responder keeps running its handlers and reporting results as always; what waits for `Drained` is only closing the Session, and until `Drained` it still accepts and runs any `Invocation` it is sent. The wait is part of the responder's `drain_timeout`, which covers the whole drain: when it runs out before `Drained` arrives, the responder closes as it does when handlers outlive the timeout. On a Session without `drain_ack`, `Drain` stops the node's claims and the Session's credits as on any Session, and is answered by nothing; an invocation the node had claimed before it read `Drain` can still arrive until the Session closes.

## Consequences

The wire carries only the frame and its meaning; the ordering guarantee, the one-answer rule and the capability gate are the node's to build, and the responder's wait for the frame is the SDK's.
