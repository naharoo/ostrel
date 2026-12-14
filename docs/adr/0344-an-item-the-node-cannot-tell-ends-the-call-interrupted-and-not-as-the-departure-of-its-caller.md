# 0344. An item the node cannot tell ends the call interrupted and not as the departure of its caller

- Status: Accepted. Amends [0339](0339-an-item-the-revision-cannot-tell-ends-the-stream-with-an-internal-final-and-cancels-the-call.md)
- Date: 2026-12-14

## Context

[0339](0339-an-item-the-revision-cannot-tell-ends-the-stream-with-an-internal-final-and-cancels-the-call.md) ends the client's stream with an `INTERNAL` final when an item cannot be told, and the conversation then found the party "gone" and cancelled the call `CALLER_DETACHED`. The stored outcome and every metric then said the client detached, where the node failed and the client never left.

## Decision

The link that could not tell the item ends the call with the existing `interrupt_stream` of the core, which stores `STREAM_INTERRUPTED` and tells the Responder as it is told of any stream the node ended, and says so to the conversation (`PartyLink::call_ended_by_node`). A conversation whose party is found gone after the node ended the call asks no cancel. Where the Backend could not take the end, the cancel follows as before, so the Responder is still stopped.

The client is still sent `final` with the `INTERNAL` outcome: what it is told is the node's failure to tell the result, which is unchanged.

## Consequences

- The stored outcome of such a call is `STREAM_INTERRUPTED`, the outcome metrics count it as the node's, and no detach is attributed to a client that did not leave.
- No wire shape is added: `STREAM_INTERRUPTED` and `interrupt_stream` exist.
