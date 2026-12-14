# 0329. An event stream carries JSON whatever the request was, framed from the conversation of the core

- Status: Accepted
- Date: 2026-12-14

## Context

The HTTP edge follows a call as server-sent events from `/v1/calls/{id}/events` and from an invoke that asks for `text/event-stream`. SSE is a UTF-8 text format, and no SSE client decodes base64 protobuf in `data:`. The loop that reads a call, orders branches before the outcome and reacts to a drain exists once, in `ostrel-core::call_conversation`, behind `PartyLink`.

## Decision

The data of every event is compact JSON, whatever the content type of the request, told in the revision the call ran under. The edge implements `PartyLink` as `EventLink`, which frames what the loop sends as events (`accepted`, `progress`, `branch`, `final`, `reconnect`) and copies none of the loop. A `final` carries `outcome` and, for a call that is not a Broadcast and ended `OK`, `result`; the branches of a Broadcast are sent as `branch` events before it. A result or declared error the revision cannot tell ends the stream with a `final` whose outcome is `INTERNAL`, never with the result left out. Items the Responder wrote that could not be forwarded end it `STREAM_INTERRUPTED`. Each event is one chunk.

## Consequences

- The same events reach a gRPC and an HTTP caller in the same order, because one loop orders them. The `PartyLink` of the HTTP edge has no stream: a request-stream is stage 2 of the work package.
