# 0460. A span's attribute values are as closed as its keys, and a Responder gets a context for a call whose caller sent none

- Status: Accepted. Amends [0447](0447-an-invocation-carries-the-attempt-spans-context.md)
- Date: 2026-12-15

## Context

`SpanAttribute` had closed keys but `String` values, so any text could be passed for a client, a tenant or a user's
attribute; a refused admission's span never named its client although the caller is known after authentication; the
binary describes every admission, so a call whose caller sent no usable trace context now reaches its Responder with
a context where it used to reach it with none, which ADR 0447 does not say.

## Decision

Each attribute takes the typed value it is made from: `Op` (an `OpId`) stands for `rpc.service`, `rpc.method` and
`ostrel.op`, `ClientId` a `ClientName`, `Tenant` a `TenantName`, `User` a `UserAttribute` that only
`SpanAttribute::user` makes, from a name the node lists and a value the user has (`user` stays public because the
exporter's tests make attributes through it). The only free texts left in a span are that user value, cut, and the
cancel reason, which its type bounds. A refused admission after the caller was identified carries `ostrel.client_id`,
and the tenant and the listed user attributes where the config asks. `SpanEventKind::RetryScheduled` and `Redelivered`
stay because the exporter converts them; nothing builds them until the stage that stores their dates. `TraceParent`,
`TraceId::from_halves` and `SpanIdDraw::draw_trace_id` are no longer public.

What a Responder sees: for a call whose caller sent no usable context, `Invocation.trace` carries
`00-<the trace the node started>-<the attempt's span id>-<its flags>`, where it carried an empty `traceparent`, with
flags `01` or `00` as the node sampled the trace at its ratio. The call's log lines carry that trace id.

## Consequences

A Responder SDK that read an empty `traceparent` as "no trace" now sees a trace of the gateway's making.
