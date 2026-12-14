# 0343. A grant of credits the Backend failed is made again at the next pass over the channels

- Status: Accepted. Amends [0338](0338-a-request-stream-over-sse-grants-an-item-back-to-the-responder-when-the-body-is-polled-past-it.md)
- Date: 2026-12-14

## Context

A caller's grant of credits that the Backend could not take stays pending in the grant the node keeps, and the next grant carries it, "which a frame of nothing makes too". A gRPC caller can send that frame. An HTTP client has nothing to send it with: the edge grants one item per item the body is polled past, so with the Responder at zero credit and nothing in flight, nothing is polled past again, nothing grants again, and the Responder waits until the call deadline or its idle timeout.

## Decision

A grant that failed is **made again at the next pass over the channels**, not left for a caller that has nothing to send. `CallerStream` remembers that its last grant failed, and the next pass, which a wake or the poll that follows every pass makes, grants again with nothing added: the credit still pending goes out. The pass runs while the Responder may still send, which is exactly when the credit matters, so no poll is armed for it. A retry that fails is logged and made again at the pass after.

The alternative of ending the call loudly was rejected: a Backend that failed one write is not a reason to fail a call that is otherwise healthy, and a persistent failure ends the call through the reads of the same Backend, as it does for the rest of the conversation.

## Consequences

- The Responder of a request-stream over SSE is never left at zero credit by one failed grant, whatever the window.
- A Backend that keeps failing is retried every stream poll interval for as long as the call lives, with a log line each time.
- The credit lost to a body dropped before it is polled past, which [0338](0338-a-request-stream-over-sse-grants-an-item-back-to-the-responder-when-the-body-is-polled-past-it.md) names, is unchanged: the call is cancelled then.
