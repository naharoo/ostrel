# 0453. Span events, links and status are converted as the OpenTelemetry data model does

- Status: Accepted. Amended by [0465](0465-the-parent-of-an-admission-span-is-exported-as-remote-and-the-parent-of-a-call-span-as-local.md)
- Date: 2026-12-15

## Context

The stage that described spans left open how they are written as OpenTelemetry span data.

## Decision

Times are Backend time as a Unix time. `retry_scheduled` carries `delay` as seconds, a double. A link points at a span of
another trace context and is marked remote. An error span carries status Error with no description, since
`ostrel.outcome` says how the call ended. `trace_flags` and `tracestate` are the caller's, and an unparseable
`tracestate` is dropped, not the span. The resource is `service.name = ostrel`, `service.instance.id` the node id and
`service.version`; the scope is `ostrel` at the version. A span's parent is not marked remote.

## Consequences

A collector shows the node's spans as the spec's table says. Marking the parent of the admission and call spans remote
needs the span to say whether its parent is the caller's, which it does not.
