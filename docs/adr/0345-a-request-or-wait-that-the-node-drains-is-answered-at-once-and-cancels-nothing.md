# 0345. A request that waits when the node drains is answered at once and cancels nothing

- Status: Accepted. Amended by [0352](0352-a-long-poll-that-the-drain-ends-reads-the-call-once-more.md)
- Date: 2026-12-14

## Context

[§6.5](../spec/06-deployment-runtime.md) says nothing of a synchronous POST that waits for its call, or a long-poll GET, when the node drains, and the cut at `node.drain_timeout` would break the response and leave the caller without the call id. Decision 11 of milestone M5 chose the answers; this records how they are built.

## Decision

A synchronous POST that waits for its call when the node starts to drain ends its wait at once and answers what `http.max_sync_wait` running out would: the call is read once more, so a call that ended as the drain started is answered with its result and a call the read refuses is answered as the refusal says, and otherwise `202 Accepted` with `Location`. A long-poll GET (`Prefer: wait=N`) answers the status it last read at once, with the `Preference-Applied` header it would have had. Both hold the drain signal the HTTP edge is handed; a request that starts to wait on a node that already drains is answered at once as well. Neither cancels the call. The answer is written when the drain starts, `node.drain_timeout` after which the connection may be cut, so the cut cannot take a connection whose answer is not yet written.

## Consequences

- A caller never loses the call id to a drain.
- `Preference-Applied: wait=N` of a long-poll that a drain ended says the wait asked for, not the wait served; the status in the body is the truth.
- A drain that begins between the admission of a synchronous call and its first read answers `202`, and the caller reads the call at its `Location`.
