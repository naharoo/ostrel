# 0140. A drain claims nothing more for the Session and is answered once

- Status: Accepted. Amends [0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md)
- Date: 2026-12-07

## Context

[ADR 0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md) fixes the frame and its ordering guarantee and leaves how the node keeps the guarantee, and what a second `Drain` does, to the node.

## Decision

A Session whose `Hello` lists `drain_ack` has its first `Drain` answered by one `Drained`; every later `Drain` is answered by nothing and is not an error. From the first `Drain` the node claims nothing for the Session: not for a grant that follows it and not at a claim tick. The Session serves one frame or one claim at a time, and a claim writes every invocation it returned before the next frame is read, so a claim in flight when `Drain` arrives completes first and every invocation it claimed precedes `Drained`; a claim that failed claimed nothing and leaves `Drained` the only frame. Results, heartbeats, re-authentication and cancels are read and answered after `Drained` until the responder closes. The node's own drain (`GoAway`) after `Drained` still ends the Session with `GoAway`; one that came first ends it before any `Drain` is read.

A Session without `drain_ack` is unchanged: `Drain` stops the claim ticks, a later grant still claims, and nothing is answered. The node lists `drain_ack` in every `Welcome`.

## Consequences

An invocation the node claimed before it read `Drain` is never lost to `RESPONDER_LOST` on a responder that waits for `Drained`; a call still queued is claimed by another registration of its group.
