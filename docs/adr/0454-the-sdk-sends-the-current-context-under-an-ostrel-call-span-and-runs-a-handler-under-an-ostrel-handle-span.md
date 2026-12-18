# 0454. The SDK sends the current context under an ostrel.call span and runs a handler under an ostrel.handle span

- Status: Accepted. Amended by [0466](0466-the-sdks-spans-name-the-system-the-op-and-the-call-and-end-as-errors-when-the-call-or-handler-failed-baggage-passes-unchanged-and-the-handler-is-built-in-its-span.md); [0636](0636-a-re-attach-names-the-context-the-call-was-submitted-with-and-the-span-of-a-stream-is-left.md); [0638](0638-the-span-of-a-streaming-call-lasts-as-long-as-its-stream-and-a-plain-attach-carries-the-current-context.md)
- Date: 2026-12-15

## Context

§28.1 has the caller SDK inject the current context and start `ostrel.call {op}` (CLIENT), and the Responder SDK start
`ostrel.handle {op}` (CONSUMER) as a child of `Invocation.trace`.

## Decision

`start`, `call`, `start_broadcast` and the opening of a streaming call begin the span and send its context, with the
`tracestate` and the baggage of the current context, percent-encoded. The span of `call` lasts until the call has its
result; that of `start` and of a streaming call ends when the node accepted the call. With no tracer provider the
spans are no-ops and the context the application already has is sent as it is; with none, nothing is sent. The handler
future runs with the handle span current, so its baggage is restored; a trace the invocation does not name usably
starts a trace.

## Consequences

The span of a streaming call does not cover its items. Re-attaching sends no context.
