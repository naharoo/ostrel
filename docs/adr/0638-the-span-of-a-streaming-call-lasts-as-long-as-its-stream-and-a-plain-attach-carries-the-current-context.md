# 0638. The span of a streaming call lasts as long as its stream, and a plain attach carries the current context

- Status: Accepted. Amends [0454](0454-the-sdk-sends-the-current-context-under-an-ostrel-call-span-and-runs-a-handler-under-an-ostrel-handle-span.md) and [0636](0636-a-re-attach-names-the-context-the-call-was-submitted-with-and-the-span-of-a-stream-is-left.md)
- Date: 2026-12-17

## Context

The `ostrel.call` span of a streaming call ended when the node accepted the call, so a trace stopped at admission, and a plain `attach` by call id sent no context.

## Decision

The pump that reads a streaming call's stream holds the span and ends it, with the status of how the call ended, before it delivers the end to the caller; a stream the caller drops ends it too. A plain `attach` names the context current where it is made (its span and baggage), none where there is neither. **No span per item or per credit**: the span table of the spec lists the call and the handle spans only, and a span per item costs on every item of a stream for what the call span's duration and the node's own item metrics already say.

## Consequences

A trace of a streaming call now shows its whole length. A stream held open for a day holds a span open for a day in the SDK's exporter queue until it ends.
