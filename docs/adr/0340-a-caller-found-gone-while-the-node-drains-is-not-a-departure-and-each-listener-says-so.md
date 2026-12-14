# 0340. A caller found gone while the node drains is not a departure, and each listener says so

- Status: Accepted. Amended by [0342](0342-a-departure-is-one-rule-on-both-edges-and-a-write-that-finds-the-caller-gone-is-one-too.md)
- Date: 2026-12-14

## Context

A request-stream whose caller leaves is cancelled `CALLER_DETACHED` ([§16.7](../spec/16-streaming.md)). A drain of the node cuts the connections it serves, and so also drops the body of an event stream; the milestone names the risk that a drained node reports its own drain as a caller departure. The order of "the body was dropped" and "the drain began" is a race.

## Decision

- The conversation of the core takes a `Departure` from the listener. `Cancels` is the rule of the gRPC edge, which a drain does not cut and which cancels a caller that left whenever it did. `CancelsUnlessDraining` is the rule of the HTTP edge: a streaming caller found gone while the node drains is not cancelled.
- The check is made once, at the moment the conversation decides on the cancel. Both orderings of the race come to the same decision: a body dropped before the drain began and found after it, and a body dropped after, are neither a departure.
- What the drain does to such a call is stage 3's: the `final` with `STREAM_INTERRUPTED` after `stream_drain_grace`. This decision leaves the drain path inert and told apart.

## Consequences

- A caller that genuinely left in the instant before a drain began, and was found after it, is not cancelled by the departure rule; the drain ends its call.
- A node whose drain is withdrawn does not exist (`Drain::start` is one way), so the check cannot flip back.
