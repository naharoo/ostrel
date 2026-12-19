# 0803. A span is not built for each item or credit of a stream, and stays so unless a consumer of traces asks

- Status: Accepted
- Date: 2026-12-19

## Context

The span of a streaming call lasts as long as its stream, and a re-attach and a plain attach carry a context ([ADR 0638](0638-the-span-of-a-streaming-call-lasts-as-long-as-its-stream-and-a-plain-attach-carries-the-current-context.md)). A span per item or per credit is in no row of the span table of [§28](../spec/28-observability.md) and would cost on every item of every stream.

## Decision

- No span per item or per credit. A trace shows a stream as one span, with the call's own attributes, and the items are counted by the stream metrics.
- The decision is reopened only by a consumer of traces that names what it needs a span per item for; the cost it would add is then measured first. The row is deleted.

## Consequences

Streams pay nothing for tracing beyond their one span. A trace of a stream cannot be read item by item; the logs of the call (`call_id`, `trace_id`) and the counters give what a span per item would.
