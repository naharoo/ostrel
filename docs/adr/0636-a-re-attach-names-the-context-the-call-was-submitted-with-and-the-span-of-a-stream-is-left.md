# 0636. A re-attach names the context the call was submitted with, and the span of a stream is left

- Status: Accepted. Amends [0454](0454-the-sdk-sends-the-current-context-under-an-ostrel-call-span-and-runs-a-handler-under-an-ostrel-handle-span.md). Amended by [0638](0638-the-span-of-a-streaming-call-lasts-as-long-as-its-stream-and-a-plain-attach-carries-the-current-context.md)
- Date: 2026-12-17

## Context

A re-attach sent no trace context, so the spans of the stream it opened were not the call's.

## Decision

A handle keeps the trace its header carried and every re-attach names it. **Not built**: the span of a streaming call still ends when the node accepted it and no item has a span, and the transport that proves an unwritten request through `hyper` ([DEFERRED.md](../DEFERRED.md), *A call started in the instant after its connection broke*): both need more than a stage, the second a connection the SDK owns under the generated client.

## Consequences

A plain `attach` by call id still sends no context.
