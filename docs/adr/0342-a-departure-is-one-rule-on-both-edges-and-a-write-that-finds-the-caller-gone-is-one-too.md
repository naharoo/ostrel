# 0342. A departure is one rule on both edges, and a write that finds the caller gone is one too

- Status: Accepted. Amends [0340](0340-a-caller-found-gone-while-the-node-drains-is-not-a-departure-and-each-listener-says-so.md)
- Date: 2026-12-14

## Context

[0340](0340-a-caller-found-gone-while-the-node-drains-is-not-a-departure-and-each-listener-says-so.md) gave the gRPC edge the departure rule `Cancels` because "a drain does not cut gRPC connections", and the HTTP edge `CancelsUnlessDraining`. The premise is false: both listener kinds are served by the same `serving()` with the same graceful shutdown, and the drain of a node cuts every data-listener connection once `drain_timeout` runs out, after `stream_drain_grace`. So a drain's own cut reads on gRPC as a caller that left, and the streaming call is cancelled `CALLER_DETACHED`: the misreport the milestone names. The same happens on gRPC when ending the streams at the drain fails and the cut follows.

The conversation of the core found a caller gone in three ways: the party sent `Gone`, a stream forward found it unreachable, and a write found it unreachable. A failed progress write or branch write ended the conversation as `Settled`, which cancels nothing, so a streaming caller first noticed gone by one of them was never cancelled. An HTTP request-stream always asks for progress, which made that path live. An invoke whose body was dropped before `accepted` was written returned before the conversation, and was not cancelled either.

## Decision

- Both edges use `CancelsUnlessDraining`: a streaming caller found gone while the node drains is the drain's to end, whichever listener served it. `Cancels` stays in the core for a listener whose connections a drain does not cut; none is one today.
- A write the party cannot take, whether a progress report, a branch result or the first event of a stream, is a departure. The conversation ends `PartyLeft`, and the cancel follows where a departure cancels: for a streaming call, unless the node drains. A call with no stream is left running, as before.
- The HTTP edge applies the same rule when `accepted` cannot be written (`cancel_departed_caller` in the core), where it had returned without the conversation.
- A switch that was dropped reads as draining for `is_draining`, as it already does for `drained`: a node whose switch is gone is gone with it, so a stream found gone on it is not a departure either.
- The role an event-stream party converses in is one constant at the HTTP edge. Nothing a party sends over an event stream asks the node to cancel on its behalf, so a role chosen per call was never observable; the protection of a joined caller is that a joined call has no `CallerStream`.

## Consequences

- A drain that cuts a gRPC connection no longer cancels the call `CALLER_DETACHED`. What the drain does to such a call, `STREAM_INTERRUPTED` after `stream_drain_grace`, is the drain's own and is unchanged: `interrupt_streams_after` ends every streaming call the node holds a party of, whichever listener admitted it.
- A caller who really leaves during a drain is cancelled at the end of the grace by the drain, not at once. The cost is bounded by `stream_drain_grace`, as it was for HTTP.
- A drain that has started and then stops cannot occur: `Drain::start` only ever sends `true`, so a body dropped during a drain and noticed later is never cancelled.
