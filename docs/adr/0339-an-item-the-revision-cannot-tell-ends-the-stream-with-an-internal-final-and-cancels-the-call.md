# 0339. An item the revision cannot tell ends the stream with an INTERNAL final and cancels the call

- Status: Accepted. Amended by [0344](0344-an-item-the-node-cannot-tell-ends-the-call-interrupted-and-not-as-the-departure-of-its-caller.md)
- Date: 2026-12-14

## Context

An item is told in the revision the call ran under. Where that revision cannot be read, or the payload does not decode in it, the item cannot be sent as JSON. Leaving it out would send the client a stream with a hole it cannot see; a `seq` that skips is not a signal a browser acts on.

## Decision

- The stream ends with the `final` event of an `INTERNAL` outcome that says the result of the call cannot be told, and the conversation takes the stream as ended by the node: the call is cancelled with `CALLER_DETACHED`, as the core does for any streaming call whose party can no longer be reached, so nothing runs for a client that will read nothing more. Unless the node drains: the departure rule of [0340](0340-a-caller-found-gone-while-the-node-drains-is-not-a-departure-and-each-listener-says-so.md) holds for this end as for a departure.
- This is the rule decision 4 of the milestone gives anything only the revision tells: it ends the stream with an `INTERNAL` outcome and is never left out.

## Consequences

- The `reason` the Responder sees is `CALLER_DETACHED` though the caller did not leave; the reason names what the core calls any end of a stream by its party. Stage 3 may name it apart if the Responder needs to.
- The detail of the outcome does not say which item.
