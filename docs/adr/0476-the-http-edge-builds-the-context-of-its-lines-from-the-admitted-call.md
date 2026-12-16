# 0476. The HTTP edge builds the context of its lines from the admitted call

- Status: Accepted
- Date: 2026-12-15

## Context

The lines of a call's own Invoke stream carry the call context. The lines of the HTTP edge's invoke, its
synchronous wait and its event stream carried none, or a context of their own made of a call id and a client.

## Decision

The HTTP edge runs an invoke under the span `CallLogContext::of_admitted` builds, then adds the caller and the
user attributes `observability.log_user_attributes` names, exactly as the gRPC edge does. The edge keeps no list
of fields. The event stream of an invoke follows under the same span; the stream of `GET /v1/calls/{id}/events`
has no admission and keeps the context a re-attach has (the call and the client).

## Consequences

- `HttpCallsSettings` carries the listed user attributes, so it is no longer `Copy`.
- The lines of a call resource (`GET`, cancel) keep writing their own `call_id` field, because no admission
  gave them a context.
